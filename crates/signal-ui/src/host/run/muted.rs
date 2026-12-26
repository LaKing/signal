//! The instances a run muted, told once.

use std::collections::BTreeMap;

use signal_core::{Frame, PortAddress};
use signal_engine::{
    ControlSink, FaultReason, HangLine, LogLine, ParameterValue, Report, SentCommand,
};
use signal_graph::ExecutionPlan;

use super::Run;

/// The values, reports and mutes of one poll, beside the session recorder.
pub(in crate::host) struct Observed<'a> {
    pub(in crate::host) values: &'a mut BTreeMap<PortAddress, ParameterValue>,
    pub(in crate::host) reports: &'a mut Vec<Report>,
    pub(in crate::host) muted: &'a mut Vec<Muted>,
    pub(in crate::host) sleeps: &'a mut Vec<(String, bool)>,
}

/// An instance the fault guard muted (`docs/semantics.md` §7, §14): it is
/// never called again in this run, so its outputs stay 0 whatever its
/// parameters are set to.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::host) struct Muted {
    pub(super) frame: Frame,
    pub(in crate::host) address: String,
    pub(super) reason: FaultReason,
    /// The instance's module type when it was muted (from the plan then):
    /// a swap that removes the instance or gives the address another type
    /// brings a new, unfaulted one (`semantics.md` §14), and the entry goes.
    pub(in crate::host) module: Option<String>,
}

/// How many other muted instances the note names before "and N more".
const MUTED_LISTED: usize = 8;

impl Muted {
    /// What the operator is told: which instance, why, and how it comes back.
    pub(super) fn message(&self) -> String {
        let (why, back) = match self.reason {
            FaultReason::NonFinite => (
                "an output or event value that is not finite",
                "with its values back in range, play the project again",
            ),
            FaultReason::Magnitude => (
                "an output or event value beyond ±10⁶",
                "with its values back in range, play the project again",
            ),
            FaultReason::EventOverflow => (
                "more than 16 events on an output in one frame",
                "with fewer events reaching it, play the project again",
            ),
            FaultReason::Panic => (
                "its call panicked",
                "its module broke the module contract; play the project again",
            ),
            FaultReason::LateResult => ("a late result", "play the project again"),
        };
        format!(
            "{} was muted at frame {} ({why}): it stays silent for the rest of this run, \
             whatever its parameters are set to; {back} (Project ▸ Restart from Files, or the \
             power off and on) to hear it",
            self.address, self.frame.0
        )
    }
}

/// Signal.app's note for the instances muted in a run: the first one's
/// message, the addresses of up to [`MUTED_LISTED`] others and how many
/// more, and, when the run dropped log records, that the list may be short
/// (a fault record may be among them). `None` when there is nothing to say.
pub(in crate::host) fn muted_message(muted: &[Muted], log_lost: bool) -> Option<String> {
    const LOST: &str =
        "log records were dropped, so an instance the fault guard muted may be missing here";
    let Some((first, rest)) = muted.split_first() else {
        return log_lost.then(|| format!("Some {LOST}"));
    };
    let mut text = first.message();
    if !rest.is_empty() {
        let named: Vec<&str> = rest
            .iter()
            .take(MUTED_LISTED)
            .map(|m| m.address.as_str())
            .collect();
        let more = rest.len().saturating_sub(MUTED_LISTED);
        let tail = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        text = format!("{text} (also muted: {}{tail})", named.join(", "));
    }
    if log_lost {
        text = format!("{text}; some {LOST}");
    }
    Some(text)
}

/// Takes the mutes `pending` (from a poll, or a reload's poll) into `run`,
/// each said once in `messages`, with the instance's module type from
/// `plan`; the note is made again when anything was taken.
pub(in crate::host) fn take_muted(
    pending: &mut Vec<Muted>,
    run: &mut Run,
    plan: Option<&ExecutionPlan>,
    messages: &mut Vec<String>,
) {
    if pending.is_empty() {
        return;
    }
    for mut muted in pending.drain(..) {
        muted.module = plan.and_then(|plan| module_at(plan, &muted.address));
        messages.push(muted.message());
        run.muted.push(muted);
    }
    run.muted_note = muted_message(&run.muted, run.log_lost);
}

/// The module type of the instance at `address` in `plan`.
pub(in crate::host) fn module_at(plan: &ExecutionPlan, address: &str) -> Option<String> {
    plan.instances
        .iter()
        .find(|i| i.address.as_str() == address)
        .map(|i| i.descriptor.type_name.to_owned())
}

impl ControlSink for Observed<'_> {
    fn report(&mut self, report: &Report, _command: &SentCommand) {
        self.reports.push(*report);
    }
    /// A fault that mutes its instance for the run: every reason but
    /// `late_result`, which only silences one block of its own (§7).
    fn log(&mut self, line: LogLine<'_>) {
        if let LogLine::Fault {
            frame,
            address,
            reason,
            ..
        } = line
            && reason != FaultReason::LateResult
        {
            self.muted.push(Muted {
                frame,
                address: address.to_string(),
                reason,
                module: None,
            });
        }
    }
    fn sleep(&mut self, members: &signal_core::InstanceAddress, asleep: bool) {
        self.sleeps.push((members.to_string(), asleep));
    }
    fn parameter(&mut self, port: &PortAddress, value: ParameterValue) {
        match self.values.get_mut(port) {
            Some(known) => *known = value,
            None => {
                self.values.insert(port.clone(), value);
            }
        }
    }
    /// A hung callback (M2.7-9): a diagnosis on stderr, not recorded.
    fn hang(&mut self, line: HangLine<'_>) {
        let running: Vec<String> = line.running.iter().map(ToString::to_string).collect();
        eprintln!(
            "signal: hang: callback {} has not returned after {:.1} ms; still running: {}",
            line.callback,
            line.waited.as_secs_f64() * 1e3,
            running.join(", ")
        );
    }
}
