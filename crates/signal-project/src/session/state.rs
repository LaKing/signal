//! The state a session's edits are checked against.

use std::collections::{BTreeMap, BTreeSet};

use signal_core::{Direction, EventPayload, Frame, InstanceAddress, ModuleDescriptor, PortShape};
use signal_graph::ExecutionPlan;

use super::edits::{Command, Edit, EditKind};
use super::{EDITS_FILE, SESSION_FILE, error};

use crate::{Diagnostic, Project};

/// An instance's state as the engine keeps it across edits and swaps.
#[derive(Clone, Copy)]
pub(super) struct Slot {
    type_name: &'static str,
    pub(super) descriptor: ModuleDescriptor,
    suspended: bool,
    edited_at: Option<Frame>,
}

/// What the engine would do with each command: mirrors its rules for
/// discarding input (`Engine::input_discards`, `docs/semantics.md` §12), so
/// that a session holds only commands that take effect.
pub(super) struct State {
    pub(super) version: u64,
    pub(super) instances: BTreeMap<InstanceAddress, Slot>,
}

impl State {
    pub(super) fn new(plan: &ExecutionPlan, version: u64) -> State {
        let mut state = State {
            version,
            instances: BTreeMap::new(),
        };
        state.swap(plan, version);
        state
    }

    /// A swap: survivors (same address and type) keep their suspension and
    /// last edit; added instances start running.
    pub(super) fn swap(&mut self, plan: &ExecutionPlan, version: u64) {
        let instances = plan
            .instances
            .iter()
            .map(|i| {
                let slot = match self.instances.get(&i.address) {
                    Some(old) if old.type_name == i.type_name => *old,
                    _ => Slot {
                        type_name: i.type_name,
                        descriptor: i.descriptor,
                        suspended: false,
                        edited_at: None,
                    },
                };
                (i.address.clone(), slot)
            })
            .collect();
        self.instances = instances;
        self.version = version;
    }

    /// Why the engine would discard `command` at `frame`, if it would.
    pub(super) fn check(&self, frame: Frame, command: &Command) -> Result<(), String> {
        match command {
            Command::Event { target, payload } => {
                let name = target.port();
                let routed = self.instances.get(&target.instance()).is_some_and(|slot| {
                    slot.descriptor.parameters.iter().any(|p| p.name == name)
                        || slot.descriptor.ports.iter().any(|p| {
                            p.name == name
                                && p.direction == Direction::In
                                && p.shape == PortShape::Events
                        })
                });
                if !routed {
                    return Err(format!(
                        "{target} is not an event input or parameter of version {} at frame {}",
                        self.version, frame.0
                    ));
                }
                let finite = match payload {
                    EventPayload::Set(value) | EventPayload::Ramp { to: value, .. } => {
                        value.is_finite()
                    }
                    EventPayload::Trigger => true,
                };
                if !finite {
                    return Err(format!("the value sent to {target} is not finite"));
                }
                Ok(())
            }
            Command::Edit { kind, address } => {
                let Some(slot) = self.instances.get(address) else {
                    return Err(format!(
                        "{address} is not an instance of version {} at frame {}",
                        self.version, frame.0
                    ));
                };
                if slot.edited_at == Some(frame) {
                    return Err(format!(
                        "{address} was already suspended or resumed at frame {}; an instance takes one edit per frame",
                        frame.0
                    ));
                }
                match (kind, slot.suspended) {
                    (EditKind::Suspend, true) => Err(format!("{address} is already suspended")),
                    (EditKind::Resume, false) => Err(format!("{address} is not suspended")),
                    _ => Ok(()),
                }
            }
            Command::Swap { .. } => Ok(()),
        }
    }

    /// Applies an edit that [`check`](State::check) accepted.
    pub(super) fn apply(&mut self, frame: Frame, command: &Command) {
        if let Command::Edit { kind, address } = command
            && let Some(slot) = self.instances.get_mut(address)
        {
            slot.suspended = *kind == EditKind::Suspend;
            slot.edited_at = Some(frame);
        }
    }
}

/// The edits at or after the session's recorded end `frames`: every command
/// of a session that records its end lies before it.
pub(super) fn end_errors(edits: &[(usize, Edit)], frames: Option<u64>) -> Vec<Diagnostic> {
    let Some(frames) = frames else {
        return Vec::new();
    };
    edits
        .iter()
        .filter(|(_, edit)| edit.frame.0 >= frames)
        .map(|(line, edit)| {
            error(
                EDITS_FILE,
                *line,
                1,
                format!(
                    "seq {} at frame {} is at or after the session's end (frames = {frames} in session.toml)",
                    edit.seq, edit.frame.0
                ),
            )
        })
        .collect()
}

/// Every rule of `edits.jsonl` (`docs/session-format.md`) that `edits`, with
/// their line numbers, break against the plans of `plans` (index = version).
pub(super) fn validate(edits: &[(usize, Edit)], plans: &[ExecutionPlan]) -> Vec<Diagnostic> {
    let at = |line: usize, message: String| error(EDITS_FILE, line, 1, message);
    let mut diagnostics = Vec::new();
    let mut seqs = BTreeSet::new();
    let mut previous: Option<(u64, u64)> = None;
    let mut next_version = 1u64;
    for (line, edit) in edits {
        let key = (edit.frame.0, edit.seq);
        if let Some(previous) = previous
            && key <= previous
        {
            diagnostics.push(at(
                *line,
                format!(
                    "(frame {}, seq {}) does not come after the previous line's (frame {}, seq {}); lines are ordered by frame, then seq",
                    key.0, key.1, previous.0, previous.1
                ),
            ));
        }
        previous = Some(previous.map_or(key, |p| p.max(key)));
        if !seqs.insert(edit.seq) {
            diagnostics.push(at(
                *line,
                format!("seq {} is used twice; seq is unique in a session", edit.seq),
            ));
        }
        if let Command::Swap { version } = edit.command {
            if version != next_version {
                diagnostics.push(at(
                    *line,
                    format!("swap to version {version}; the next version is {next_version}"),
                ));
            } else if usize::try_from(version).map_or(true, |v| v >= plans.len()) {
                diagnostics.push(at(
                    *line,
                    format!(
                        "swap to version {version}, which session.toml does not list (versions 0 to {})",
                        plans.len().saturating_sub(1)
                    ),
                ));
            }
            next_version = next_version.max(version).saturating_add(1);
        }
    }
    if diagnostics.is_empty() && usize::try_from(next_version).ok() != Some(plans.len()) {
        diagnostics.push(error(
            SESSION_FILE,
            1,
            1,
            format!(
                "session.toml lists {} versions but edits.jsonl swaps to versions 1 to {}",
                plans.len(),
                next_version - 1
            ),
        ));
    }
    if !diagnostics.is_empty() {
        return diagnostics;
    }

    // Each frame's swap applies before the frame's other commands, whatever
    // their seq (the engine commits it first).
    let Some(first) = plans.first() else {
        return diagnostics;
    };
    let mut state = State::new(first, 0);
    let mut start = 0;
    while let Some((_, head)) = edits.get(start) {
        let frame = head.frame;
        let end = start + edits[start..].partition_point(|(_, e)| e.frame == frame);
        let group = &edits[start..end];
        let mut swapped = false;
        for (line, edit) in group {
            if let Command::Swap { version } = edit.command {
                if swapped {
                    diagnostics.push(at(
                        *line,
                        format!("a second swap at frame {}; at most one per frame", frame.0),
                    ));
                } else if let Some(plan) = usize::try_from(version).ok().and_then(|v| plans.get(v))
                {
                    state.swap(plan, version);
                }
                swapped = true;
            }
        }
        for (line, edit) in group {
            match state.check(frame, &edit.command) {
                Ok(()) => state.apply(frame, &edit.command),
                Err(message) => diagnostics.push(at(*line, message)),
            }
        }
        start = end;
    }
    diagnostics
}

/// The main audio sink of `project`'s `plan` (ADR 0038 §4: the play side of
/// role `main`, else the first in canonical order): its address and number
/// of signal inputs, or the diagnostics that say why there is none. A plan
/// of one audio sink gives that sink, whatever its role. What a session
/// records and a replay renders (`audio.wav`); a live run plays every play
/// side ([`crate::device::play_sides`]).
pub fn sink_of(
    project: &Project,
    plan: &ExecutionPlan,
) -> Result<(InstanceAddress, usize), Vec<Diagnostic>> {
    let sides = crate::device::play_sides(project, plan);
    match crate::device::main_side(&sides) {
        Some(side) => Ok((side.address.clone(), side.width)),
        None => Err(vec![project.instances_error(
            "the project has no audio sink (an instance of `std.audio_out`, or a device slot); it needs one"
                .to_owned(),
        )]),
    }
}
