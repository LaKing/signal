//! Structural changes sent as swaps, and a folder reloaded.

use std::path::Path;

use signal_core::{Frame, Registry};
use signal_engine::{ControlSink, Stamp};
use signal_output::Controller;

use super::Applied;
use super::edits::{Bases, Both, EditError, send_edit_with_bases};
use crate::session::LiveRecorder;
use crate::{Diagnostic, Project};

/// One swap of a structural edit: the project it plays, the instances it
/// removes (suspended first) and the survivors' changed parameters.
pub(super) struct Step<P = Project> {
    pub(super) project: P,
    pub(super) removed: Vec<signal_core::InstanceAddress>,
    pub(super) sets: Vec<crate::ParameterChange>,
}

/// The slots of `new`'s own files whose content differs from `old`'s, both
/// loaded: a Replace each (ADR 0037 §6). Another `load` whose content plans
/// alike (the same instances, types, parameters and wiring under the slot,
/// as an own copy of it under another name does) is no Replace: the edit is
/// an ordinary one, which changes nothing that plays.
pub(super) fn replaced_slots(
    old: &Project,
    new: &Project,
    registry: &Registry,
) -> Vec<crate::slot::SlotKey> {
    let before = old.slot_contents();
    new.slot_contents()
        .into_iter()
        .filter(|(key, content)| before.get(key).is_some_and(|c| c != content))
        .map(|(key, _)| key)
        .filter(|key| {
            let (was, now) = (
                old.slot_content_plan(key, registry),
                new.slot_content_plan(key, registry),
            );
            was.is_none() || was != now
        })
        .collect()
}

/// Sends `steps` (one swap each; only the first may remove instances), the
/// first at the default frame, after its removals' fade, each next one a
/// frame after the one before. Nothing is sent unless every swap is
/// prepared and the Controller can take every command, and the resumes
/// that would undo the suspends, now.
pub(super) fn send_swaps(
    controller: &mut Controller,
    live: &mut LiveRecorder,
    observer: &mut impl ControlSink,
    steps: Vec<Step>,
    applied: &mut Applied,
) -> Result<(Project, Applied), EditError> {
    let removed = steps
        .first()
        .map_or(&[][..], |s| s.removed.as_slice())
        .to_vec();
    // Nothing is sent unless the whole edit can complete: a removal
    // stopped half-way would leave instances suspended in the plan that
    // keeps playing. So the swaps are prepared first (every refusal but a
    // full queue happens there), and the batch (suspends, swaps, sets) and
    // the resumes that would undo the suspends must all fit in the queue.
    let commands = 2 * removed.len() + steps.iter().map(|s| 1 + s.sets.len()).sum::<usize>();
    controller.poll(&mut Both(live, observer));
    room(controller, commands)?;
    let unsend = |live: &mut LiveRecorder, count: usize| {
        for _ in 0..count {
            live.swap_not_sent();
        }
    };
    // The projects that play, kept as planned: re-reading one from its files
    // in memory would lose what it includes (ADR 0035).
    let mut planned = Vec::new();
    let mut readies: Vec<signal_output::ReadySwap> = Vec::new();
    for step in &steps {
        let plan = match live.swap_plan(step.project.clone()) {
            Ok(plan) => plan,
            Err(error) => {
                unsend(live, planned.len());
                return Err(EditError::Refused(error.to_string()));
            }
        };
        let ready = match readies.last() {
            None => controller.prepare_swap(&plan),
            Some(previous) => controller.prepare_swap_after(previous, &plan),
        };
        planned.push(plan.version);
        match ready {
            Ok(ready) => readies.push(ready),
            Err(error) => {
                unsend(live, planned.len());
                return Err(EditError::Refused(format!("{error}; nothing was sent")));
            }
        }
    }
    // Preparing can take long while the runner plays on: poll again so the
    // frames below come from a fresh status, not one stale by the
    // preparation (else the suspend and the swap could both be late and
    // land on one frame, skipping the removal's fade).
    controller.poll(&mut Both(live, observer));
    if let Err(error) = room(controller, commands) {
        unsend(live, planned.len());
        return Err(error);
    }

    let start = controller.default_frame();
    let mut unsent = |count: usize| unsend(live, count);
    let playing = send_prepared(
        controller,
        &mut unsent,
        start,
        steps.into_iter().zip(readies).zip(planned).collect(),
        applied,
    )?;
    Ok((playing, *applied))
}

/// A step with its prepared swap and the plan version it records.
pub(super) type Prepared<P, R> = ((Step<P>, R), u64);

/// What sends an edit's commands: the Controller, or a test's stand-in.
pub(super) trait Sender {
    /// A prepared swap.
    type Ready;
    fn suspend(&mut self, address: signal_core::InstanceAddress, stamp: Stamp) -> Sent;
    fn resume(&mut self, address: signal_core::InstanceAddress, stamp: Stamp) -> Sent;
    fn swap(&mut self, ready: Self::Ready, stamp: Stamp) -> Sent;
    fn event(&mut self, change: crate::ParameterChange, stamp: Stamp) -> Sent;
    fn removal_swap_frame(&self, suspend: Frame) -> Frame;
}

pub(super) type Sent = Result<(), signal_engine::ControlError>;

impl Sender for Controller {
    type Ready = signal_output::ReadySwap;
    fn suspend(&mut self, address: signal_core::InstanceAddress, stamp: Stamp) -> Sent {
        self.send_suspend(address, stamp).map(|_| ())
    }
    fn resume(&mut self, address: signal_core::InstanceAddress, stamp: Stamp) -> Sent {
        self.send_resume(address, stamp).map(|_| ())
    }
    fn swap(&mut self, ready: Self::Ready, stamp: Stamp) -> Sent {
        self.send_swap(ready, stamp).map(|_| ())
    }
    fn event(&mut self, change: crate::ParameterChange, stamp: Stamp) -> Sent {
        self.send_event(change.port, change.payload, stamp)
            .map(|_| ())
    }
    fn removal_swap_frame(&self, suspend: Frame) -> Frame {
        std::ops::Deref::deref(self).removal_swap_frame(suspend)
    }
}

/// Sends prepared `steps` (each with its swap and the plan version it
/// records): the first step's removals suspended at `start`, its swap after
/// their fade (or at `start`), each next swap a frame after the one before,
/// each step's sets at its swap's frame. Returns what plays once they apply.
///
/// Until the first swap is sent, a refusal sends nothing more: the suspends
/// sent are resumed, every swap is unsent (`unsend`), and the edit is an
/// error, the running project unchanged. Once a swap has gone out, it plays
/// whatever follows: a later refusal (a set, the next swap) stops there,
/// unsends the swaps not sent, marks the edit `unfinished`, and returns the
/// project of the last swap sent, so the caller's running project is the
/// engine's (the queue was counted first, so only a desynchronised
/// Controller refuses then).
pub(super) fn send_prepared<S: Sender, P>(
    sender: &mut S,
    unsend: &mut dyn FnMut(usize),
    start: Frame,
    steps: Vec<Prepared<P, S::Ready>>,
    applied: &mut Applied,
) -> Result<P, EditError> {
    let refused = |error: signal_engine::ControlError| EditError::Refused(error.to_string());
    let count = steps.len();
    let removed = steps
        .first()
        .map_or(&[][..], |((s, _), _)| s.removed.as_slice())
        .to_vec();
    let resume_all = |sender: &mut S, upto: usize| {
        for address in &removed[..upto] {
            let _ = sender.resume(address.clone(), Stamp::At(Frame(start.0 + 1)));
        }
    };
    for (i, address) in removed.iter().enumerate() {
        if let Err(error) = sender.suspend(address.clone(), Stamp::At(start)) {
            unsend(count);
            resume_all(sender, i);
            return Err(refused(error));
        }
        applied.removed += 1;
    }
    let mut frame = if removed.is_empty() {
        start
    } else {
        sender.removal_swap_frame(start)
    };
    let mut playing = None;
    'steps: for (i, ((step, ready), version)) in steps.into_iter().enumerate() {
        if let Err(error) = sender.swap(ready, Stamp::At(frame)) {
            unsend(count - i);
            if i == 0 {
                resume_all(sender, removed.len());
                return Err(refused(error));
            }
            // A Replace whose unload went out and whose load did not: the
            // slot plays empty, which is what runs now.
            applied.unfinished = true;
            break;
        }
        if i == 0 {
            applied.swap = Some(version);
        } else {
            applied.load_swap = Some(version);
        }
        playing = Some(step.project);
        for change in step.sets {
            if sender.event(change, Stamp::At(frame)).is_err() {
                // The swap plays; what follows it does not go out.
                unsend(count - i - 1);
                applied.unfinished = true;
                break 'steps;
            }
            applied.sets += 1;
        }
        frame = Frame(frame.0.saturating_add(1));
    }
    playing.ok_or_else(|| EditError::Refused("nothing was sent".to_owned()))
}

/// Why [`reload`] kept the running project.
#[derive(Debug)]
pub enum ReloadError {
    /// The folder's project does not load, or cannot replace the running one;
    /// the diagnostics' files are joined to the folder ([`located`](crate::located)).
    Invalid(Vec<Diagnostic>),
    /// The folder could not be read, or the Controller refused the edit.
    Failed(String),
}

/// What `--watch` (and Signal.app) does when a project folder changed: loads
/// `dir` and sends the edit from `current` to it ([`send_edit`](crate::live::edits::send_edit)). On success
/// `current` is the new project; on an error nothing changed and the last
/// good version keeps playing.
pub fn reload(
    controller: &mut Controller,
    live: &mut LiveRecorder,
    current: &mut Project,
    dir: &Path,
    registry: &Registry,
) -> Result<Applied, ReloadError> {
    reload_observed(controller, live, &mut (), current, dir, registry)
}

/// [`reload`], with the Controller's polls during the edit also handed to
/// `observer` ([`send_edit_observed`](crate::live::edits::send_edit_observed)).
pub fn reload_observed(
    controller: &mut Controller,
    live: &mut LiveRecorder,
    observer: &mut impl ControlSink,
    current: &mut Project,
    dir: &Path,
    registry: &Registry,
) -> Result<Applied, ReloadError> {
    reload_with_bases(controller, live, observer, current, dir, registry, &|_| {
        None
    })
}

/// [`reload_observed`] with the live `bases` ([`send_edit_with_bases`]).
pub fn reload_with_bases(
    controller: &mut Controller,
    live: &mut LiveRecorder,
    observer: &mut impl ControlSink,
    current: &mut Project,
    dir: &Path,
    registry: &Registry,
    bases: Bases<'_>,
) -> Result<Applied, ReloadError> {
    let new = match Project::load(dir) {
        Ok(new) => new,
        Err(crate::LoadError::Invalid(diagnostics)) => {
            return Err(ReloadError::Invalid(crate::located(dir, diagnostics)));
        }
        Err(error) => return Err(ReloadError::Failed(error.to_string())),
    };
    match send_edit_with_bases(controller, live, observer, current, new, registry, bases) {
        Ok((project, applied)) => {
            *current = project;
            Ok(applied)
        }
        Err(EditError::Invalid(diagnostics)) => {
            Err(ReloadError::Invalid(crate::located(dir, diagnostics)))
        }
        Err(EditError::Refused(message)) => Err(ReloadError::Failed(message)),
    }
}

/// Refuses an edit of `commands` commands that the Controller cannot take
/// whole now; nothing is sent.
pub(super) fn room(controller: &Controller, commands: usize) -> Result<(), EditError> {
    let available = controller.available();
    if commands <= available {
        return Ok(());
    }
    let in_flight = controller.in_flight();
    // More than the whole queue holds: no wait makes room, so it is no
    // refusal to retry (a watch would reload it every poll) but an edit to
    // split.
    let capacity = available + in_flight;
    if commands > capacity {
        return Err(EditError::Invalid(vec![Diagnostic {
            severity: crate::Severity::Error,
            file: crate::PROJECT_FILE.to_owned(),
            line: 1,
            column: 1,
            message: format!(
                "the edit needs {commands} commands, more than the command queue holds \
                 ({capacity}); nothing was sent. Split it: save fewer changes at once (each \
                 removal also reserves its resume)"
            ),
        }]));
    }
    Err(EditError::Refused(format!(
        "the edit needs {commands} commands but the command queue has room for {available} \
         ({in_flight} in flight, at most {}); nothing was sent. Save again once the \
         commands in flight have applied, or remove fewer instances at once (one save \
         can remove at most about half the queue: each removal also reserves its resume)",
        available + in_flight
    )))
}
