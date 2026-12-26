//! An edit of the files sent to the running project.

use std::fmt;

use signal_core::{Frame, PortAddress, Registry};
use signal_engine::{
    BoundaryLine, ControlSink, HangLine, LogLine, ParameterValue, Report, RunnerStatus,
    SentCommand, Stamp,
};
use signal_output::Controller;

use super::Applied;
use super::swaps::{Step, replaced_slots, room, send_swaps};
use crate::session::{LiveRecorder, sink_of};
use crate::{Diagnostic, Project, ProjectEdit, diff};

/// Why [`send_edit`] sent nothing (or not everything).
#[derive(Debug)]
pub enum EditError {
    /// The new project cannot replace the running one: its plan is invalid,
    /// it changes the seed or audio sink (a changed sample rate is no error,
    /// ADR 0036).
    Invalid(Vec<Diagnostic>),
    /// The Controller refused a command (a full queue, a refused swap).
    Refused(String),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::Invalid(diagnostics) => {
                for (i, diagnostic) in diagnostics.iter().enumerate() {
                    if i > 0 {
                        writeln!(f)?;
                    }
                    write!(f, "{diagnostic}")?;
                }
                Ok(())
            }
            EditError::Refused(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for EditError {}

/// Sends the edit that turns the running `old` project into `new` (M2-2
/// [`diff`]) through `controller`, recorded by `live`, and returns the project
/// now running.
///
/// Parameter changes are `set`s stamped [`Stamp::Default`]. A structural
/// change is a swap at the default frame with the survivors' changed
/// parameters stamped for the same frame; removed instances are first
/// suspended there and the swap follows at the removal frame
/// (`docs/semantics.md` §12, "Removal"). The Controller is polled first, so
/// the default frame is current. Nothing is sent when the new project cannot
/// replace the old one, when its swap cannot be prepared
/// ([`Controller::prepare_swap`](signal_engine::Controller::prepare_swap)), or when the Controller cannot take every
/// command of the edit, and the resumes that would undo its suspends, now
/// ([`Controller::available`](signal_engine::Controller::available)).
pub fn send_edit(
    controller: &mut Controller,
    live: &mut LiveRecorder,
    old: &Project,
    new: Project,
    registry: &Registry,
) -> Result<(Project, Applied), EditError> {
    send_edit_observed(controller, live, &mut (), old, new, registry)
}

/// Both sinks of one poll: everything goes to the first, then the second.
pub struct Both<'a, A, B>(pub &'a mut A, pub &'a mut B);

impl<A: ControlSink, B: ControlSink> ControlSink for Both<'_, A, B> {
    fn report(&mut self, report: &Report, command: &SentCommand) {
        self.0.report(report, command);
        self.1.report(report, command);
    }
    fn log(&mut self, line: LogLine<'_>) {
        self.0.log(line);
        self.1.log(line);
    }
    fn parameter(&mut self, port: &PortAddress, value: ParameterValue) {
        self.0.parameter(port, value);
        self.1.parameter(port, value);
    }
    fn sleep(&mut self, members: &signal_core::InstanceAddress, asleep: bool) {
        self.0.sleep(members, asleep);
        self.1.sleep(members, asleep);
    }
    fn status(&mut self, status: &RunnerStatus) {
        self.0.status(status);
        self.1.status(status);
    }
    fn boundary(&mut self, line: BoundaryLine<'_>) {
        self.0.boundary(line);
        self.1.boundary(line);
    }
    fn hang(&mut self, line: HangLine<'_>) {
        self.0.hang(line);
        self.1.hang(line);
    }
    fn frontier(&mut self, next_frame: Frame) {
        self.0.frontier(next_frame);
        self.1.frontier(next_frame);
    }
}

/// A structural edit keeps the running project's audio sink: the same
/// instance with as many inputs (`old` planned as `before`, `new` as `plan`).
fn same_sink(
    old: &Project,
    before: &signal_graph::ExecutionPlan,
    new: &Project,
    plan: &signal_graph::ExecutionPlan,
) -> Result<(), Vec<crate::Diagnostic>> {
    let sink = sink_of(old, before)?;
    let after = sink_of(new, plan)?;
    if after != sink {
        return Err(vec![new.instance_error(
            &after.0,
            format!(
                "{}: the audio sink must stay {} with {} inputs while the project plays; restart to change it",
                after.0, sink.0, sink.1
            ),
        )]);
    }
    same_sides(old, before, new, plan)
}

/// An edit keeps the running project's play and capture sides with their
/// roles (`old` planned as `before`, `new` as `plan`): the run routes them
/// when it starts. Checked for every live edit, a parameter-only one too
/// (the audit of 2026-11-14: a re-role changes no instance, connection or
/// value, so it diffed as no change and was accepted).
fn same_sides(
    old: &Project,
    before: &signal_graph::ExecutionPlan,
    new: &Project,
    plan: &signal_graph::ExecutionPlan,
) -> Result<(), Vec<crate::Diagnostic>> {
    // ADR 0038: the run routes its play sides when it starts (and the engine
    // keeps a run's sinks): adding, removing or re-roling one needs a
    // restart.
    let sides = |project: &Project, plan: &signal_graph::ExecutionPlan| {
        let mut sides: Vec<(String, String, usize)> = crate::device::play_sides(project, plan)
            .into_iter()
            .map(|s| (s.address.to_string(), s.role, s.width))
            .collect();
        sides.sort();
        sides
    };
    let (was, now) = (sides(old, before), sides(new, plan));
    if was != now {
        let list = |sides: &[(String, String, usize)]| {
            sides
                .iter()
                .map(|(address, role, _)| format!("{address} ({role})"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        return Err(vec![new.instances_error(format!(
            "the outputs must stay {} while the project plays (now {}); restart to change them",
            list(&was),
            list(&now)
        ))]);
    }
    // ADR 0038 §7: the run opens its inputs when it starts; a capture side
    // added, removed or re-roled live would read 0 until a restart.
    let captures = |project: &Project, plan: &signal_graph::ExecutionPlan| {
        let mut sides: Vec<(String, String, usize)> = crate::device::capture_sides(project, plan)
            .into_iter()
            .map(|s| (s.address.to_string(), s.role, s.width))
            .collect();
        sides.sort();
        sides
    };
    let (was, now) = (captures(old, before), captures(new, plan));
    if was != now {
        let list = |sides: &[(String, String, usize)]| {
            if sides.is_empty() {
                return "none".to_owned();
            }
            sides
                .iter()
                .map(|(address, role, _)| format!("{address} ({role})"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        return Err(vec![new.instances_error(format!(
            "the inputs must stay {} while the project plays (now {}); restart to change them",
            list(&was),
            list(&now)
        ))]);
    }
    // ADR 0057: the run binds its external sides when it starts (each `dmx`
    // slot's Art-Net target, each `osc` and `midi` slot's listener) by role
    // and kind, with the slot's ports in order; any of them changed live
    // would keep the old binding until a restart.
    let external = |project: &Project, plan: &signal_graph::ExecutionPlan| {
        let mut sides: Vec<(String, String, String, Vec<String>)> =
            crate::device::data_sides(project, plan)
                .into_iter()
                .chain(crate::device::control_sides(project, plan))
                .map(|s| (s.address.to_string(), s.role, s.kind, s.ports))
                .collect();
        sides.sort();
        sides
    };
    let (was, now) = (external(old, before), external(new, plan));
    if was != now {
        let list = |sides: &[(String, String, String, Vec<String>)]| {
            if sides.is_empty() {
                return "none".to_owned();
            }
            sides
                .iter()
                .map(|(address, role, kind, ports)| {
                    format!("{address} ({kind} {role}: {})", ports.join(", "))
                })
                .collect::<Vec<_>>()
                .join("; ")
        };
        return Err(vec![new.instances_error(format!(
            "the external sides must stay {} while the project plays (now {}); restart to change them",
            list(&was),
            list(&now)
        ))]);
    }
    Ok(())
}

/// Whether `new`, planned as `planned`, could replace the running `old` by a
/// live edit, with the same checks as [`send_edit`] (the diff, and the audio
/// sink kept by a structural edit), without sending anything: what a patch
/// is checked with before it is written (M2.9-3). `running` is `old`'s plan
/// when the caller holds it (`old` is planned again otherwise).
pub fn check_edit(
    old: &Project,
    running: Option<&signal_graph::ExecutionPlan>,
    new: &Project,
    planned: signal_graph::ExecutionPlan,
    registry: &Registry,
) -> Result<(), Vec<crate::Diagnostic>> {
    crate::diff::restart(old, new)?;
    let planned_old;
    let before = match running {
        Some(plan) => plan,
        None => {
            planned_old = old.plan(registry)?.plan;
            &planned_old
        }
    };
    let options = crate::DiffOptions::default();
    let devices_changed = old.device_slots() != new.device_slots();
    match crate::diff::diff_plans(old, before, new, planned, &options)? {
        // The same instances: a changed device slot is a changed role.
        ProjectEdit::Parameters(_) if devices_changed => same_sides(old, before, new, before),
        ProjectEdit::Parameters(_) => Ok(()),
        ProjectEdit::Structural { plan, .. } => same_sink(old, before, new, &plan),
    }
}

/// [`send_edit`], with the Controller's polls during the edit also handed to
/// `observer` (a UI's acknowledgements and values, M2.8-1).
///
/// **A Replace** (ADR 0037 §6): when a slot of the project's own files
/// changes what it loads (another canonical `load`, both loaded), the edit is
/// sent as an unload, then a load: the old content is suspended at *s*, the
/// plan with those slots empty (as `slot.unload` writes them, the rest of
/// the edit included) is swapped in at *s* + *F*, and the new project at
/// *s* + *F* + 1, so the old content fades out to +0.0, the new one fades in,
/// and no state carries over, even between instances whose address and type
/// the two contents share. Both swaps are prepared before anything is sent
/// ([`Controller::prepare_swap_after`](signal_engine::Controller::prepare_swap_after)), and the Controller must take every
/// command of both.
pub fn send_edit_observed(
    controller: &mut Controller,
    live: &mut LiveRecorder,
    observer: &mut impl ControlSink,
    old: &Project,
    new: Project,
    registry: &Registry,
) -> Result<(Project, Applied), EditError> {
    send_edit_with_bases(controller, live, observer, old, new, registry, &|_| None)
}

/// The live bases of the running plan's parameters as an observer last saw
/// them (`ControlSink::parameter`), by port; `None` where none was seen.
pub type Bases<'a> = &'a dyn Fn(&PortAddress) -> Option<f64>;

/// [`send_edit_observed`], with `bases` giving the running parameters'
/// live bases: a swap that adds voices to a polyphonic slot (ADR 0044 §8)
/// also sends each added voice, stamped for the swap's frame, a `set` of
/// every parameter whose surviving voice `v0` has another live base than
/// the new plan's value, and a `ramp` where a ramp sent to `v0` is still in
/// progress (to its target over its remaining frames), so the added voices
/// match the survivors. These sends are recorded like every edit, so a
/// replay reproduces them.
pub fn send_edit_with_bases(
    controller: &mut Controller,
    live: &mut LiveRecorder,
    observer: &mut impl ControlSink,
    old: &Project,
    new: Project,
    registry: &Registry,
    bases: Bases<'_>,
) -> Result<(Project, Applied), EditError> {
    let edit = diff(old, &new, registry).map_err(EditError::Invalid)?;
    let refused = |error: signal_engine::ControlError| EditError::Refused(error.to_string());
    let mut applied = Applied::default();
    // A Replace is one even when the two contents plan alike but for their
    // values (the same instances, other parameters): no state carries over.
    let replaced = replaced_slots(old, &new, registry);
    match edit {
        ProjectEdit::Parameters(changes) if replaced.is_empty() => {
            // The same instances: a changed device slot is a changed role.
            if old.device_slots() != new.device_slots() {
                let before = old.plan(registry).map_err(EditError::Invalid)?.plan;
                same_sides(old, &before, &new, &before).map_err(EditError::Invalid)?;
            }
            controller.poll(&mut Both(live, observer));
            room(controller, changes.len())?;
            for change in changes {
                controller
                    .send_event(change.port, change.payload, Stamp::Default)
                    .map_err(refused)?;
                applied.sets += 1;
            }
            Ok((new, applied))
        }
        edit => {
            let before = old.plan(registry).map_err(EditError::Invalid)?.plan;
            let steps = if let ProjectEdit::Structural {
                plan,
                removed,
                sets,
                ..
            } = edit
                && replaced.is_empty()
            {
                same_sink(old, &before, &new, &plan).map_err(EditError::Invalid)?;
                let mut sets = sets;
                sets.extend(voice_catch_up(
                    &before,
                    &plan,
                    bases,
                    live,
                    controller.default_frame(),
                ));
                vec![Step {
                    project: new,
                    removed,
                    sets,
                }]
            } else {
                // Unload, then load: the slots emptied first, with the rest
                // of the edit; then their new content, which only adds.
                let empty = new.with_slots_emptied(&replaced);
                let unload = diff(old, &empty, registry).map_err(EditError::Invalid)?;
                let load = diff(&empty, &new, registry).map_err(EditError::Invalid)?;
                let mut steps = Vec::new();
                for (project, edit) in [(empty, unload), (new, load)] {
                    match edit {
                        ProjectEdit::Structural {
                            plan,
                            removed,
                            sets,
                            ..
                        } => {
                            same_sink(old, &before, &project, &plan).map_err(EditError::Invalid)?;
                            steps.push(Step {
                                project,
                                removed,
                                sets,
                            });
                        }
                        // Nothing to swap (content without instances): its
                        // sets, if any, go with the step before.
                        ProjectEdit::Parameters(changes) => match steps.last_mut() {
                            Some(last) => {
                                last.project = project;
                                last.sets.extend(changes);
                            }
                            None => steps.push(Step {
                                project,
                                removed: Vec::new(),
                                sets: changes,
                            }),
                        },
                    }
                }
                if steps.iter().skip(1).any(|s| !s.removed.is_empty()) {
                    return Err(EditError::Refused(
                        "a Replace's load would remove instances; nothing was sent".to_owned(),
                    ));
                }
                applied.replaced = replaced.len();
                steps
            };
            send_swaps(controller, live, observer, steps, &mut applied)
        }
    }
}

/// ADR 0044 §8: what brings the voices `after` adds to a polyphonic slot
/// (an added instance under `<slot>/v<e>`, beside a `<slot>/alloc` of
/// `std.voice_alloc`) to the live state of the surviving voice `v0`: for
/// each parameter, a `ramp` to the target of a ramp sent to `v0` still in
/// progress at `now`, else a `set` of `v0`'s live base where it differs
/// from the value `after` plans.
fn voice_catch_up(
    before: &signal_graph::ExecutionPlan,
    after: &signal_graph::ExecutionPlan,
    bases: Bases<'_>,
    live: &LiveRecorder,
    now: Frame,
) -> Vec<crate::ParameterChange> {
    use signal_core::EventPayload;
    let slots: Vec<String> = after
        .instances
        .iter()
        .filter(|i| i.type_name == "std.voice_alloc")
        .filter_map(|i| i.address.as_str().strip_suffix("/alloc").map(str::to_owned))
        .collect();
    if slots.is_empty() {
        return Vec::new();
    }
    let survivors: std::collections::BTreeSet<&str> = before
        .instances
        .iter()
        .map(|i| i.address.as_str())
        .collect();
    // The surviving voice an added one copies: `<slot>/v0<rest>`.
    let reference = |address: &str| -> Option<String> {
        slots.iter().find_map(|slot| {
            let rest = address.strip_prefix(slot.as_str())?.strip_prefix("/v")?;
            let digits = rest.find('/').unwrap_or(rest.len());
            let (index, rest) = rest.split_at(digits);
            (!index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()) && index != "0")
                .then(|| format!("{slot}/v0{rest}"))
        })
    };
    let added: Vec<(&signal_graph::PlanInstance, String)> = after
        .instances
        .iter()
        .filter(|i| !survivors.contains(i.address.as_str()))
        .filter_map(|i| {
            let r = reference(i.address.as_str())?;
            survivors.contains(r.as_str()).then_some((i, r))
        })
        .collect();
    if added.is_empty() {
        return Vec::new();
    }
    let history = live.recorder().edits();
    let mut sends = Vec::new();
    for (instance, reference) in added {
        let (Ok(at), Ok(from)) = (
            instance
                .address
                .as_str()
                .parse::<signal_core::InstanceAddress>(),
            reference.parse::<signal_core::InstanceAddress>(),
        ) else {
            continue;
        };
        for (name, planned) in &instance.parameters {
            let (Ok(port), Ok(source)) =
                (PortAddress::new(&at, name), PortAddress::new(&from, name))
            else {
                continue;
            };
            let events: Vec<(Frame, EventPayload)> = history
                .iter()
                .filter_map(|e| match &e.command {
                    crate::session::Command::Event { target, payload } if *target == source => {
                        Some((e.frame, *payload))
                    }
                    _ => None,
                })
                .collect();
            if let Some(&(frame, EventPayload::Ramp { to, frames, curve })) = events.last() {
                let end = frame.0.saturating_add(frames);
                if end > now.0 {
                    // The survivor's value now (`semantics.md` §6's ramp
                    // values), then the rest of its ramp: the added voice
                    // starts where the survivor is, not at its planned value.
                    let start = before
                        .instances
                        .iter()
                        .find(|i| i.address.as_str() == reference)
                        .and_then(|i| i.parameters.get(name))
                        .copied()
                        .unwrap_or(*planned);
                    sends.push(crate::ParameterChange {
                        port: port.clone(),
                        payload: EventPayload::Set(base_at(start, &events, now)),
                    });
                    sends.push(crate::ParameterChange {
                        port,
                        payload: EventPayload::Ramp {
                            to,
                            frames: end - now.0,
                            curve,
                        },
                    });
                    continue;
                }
            }
            if let Some(base) = bases(&source)
                && base.to_bits() != planned.to_bits()
            {
                sends.push(crate::ParameterChange {
                    port,
                    payload: EventPayload::Set(base),
                });
            }
        }
    }
    sends
}

/// A parameter's base at frame `at`, from `start` (its planned value) and
/// the `set`s and `ramp`s it was sent, in order (`semantics.md` §6: a ramp
/// of *N* frames from base *b* at *n₀* is *b* + (*to* − *b*)·*c*(*i*/*N*)
/// *i* frames on, exactly *to* from *N* on).
fn base_at(start: f64, events: &[(Frame, signal_core::EventPayload)], at: Frame) -> f64 {
    use signal_core::EventPayload;
    let value =
        |ramp: Option<(f64, f64, u64, u64, signal_core::Curve)>, base: f64, n: u64| match ramp {
            Some((b, to, frames, n0, curve)) => {
                let i = n.saturating_sub(n0);
                if i >= frames {
                    to
                } else {
                    b + (to - b) * curve.eval(i as f64 / frames as f64)
                }
            }
            None => base,
        };
    let mut base = start;
    let mut ramp = None;
    for (frame, payload) in events.iter().filter(|(f, _)| *f <= at) {
        let now = value(ramp, base, frame.0);
        match *payload {
            EventPayload::Set(v) => {
                base = v;
                ramp = None;
            }
            EventPayload::Ramp { to, frames: 0, .. } => {
                base = to;
                ramp = None;
            }
            EventPayload::Ramp { to, frames, curve } => {
                base = now;
                ramp = Some((now, to, frames, frame.0, curve));
            }
            _ => {}
        }
    }
    value(ramp, base, at.0)
}
