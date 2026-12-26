//! A session's timed edits: their lines in the file, and the state they are
//! checked against.

use std::fmt;

use serde::Deserialize;
use signal_core::{Curve, EventPayload, Frame, InstanceAddress, PortAddress};

/// A suspend or a resume (ADR 0016 §1a).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    /// The instance's time stops.
    Suspend,
    /// The instance's time runs again.
    Resume,
}

/// One recorded command.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// An external event: `set`, `ramp` or `trigger`. Its sequence number is
    /// the edit's `seq`.
    Event {
        /// An event input or parameter of the plan running at the frame.
        target: PortAddress,
        /// The event.
        payload: EventPayload,
    },
    /// A suspend or resume of an instance.
    Edit {
        /// Which.
        kind: EditKind,
        /// The instance.
        address: InstanceAddress,
    },
    /// A swap to plan version `version` (`projects/v<version>/`).
    Swap {
        /// The version swapped in.
        version: u64,
    },
}

/// A command and its effective frame: one line of `edits.jsonl`.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    /// The effective frame: the frame from which the command applies.
    pub frame: Frame,
    /// Unique in the session; the external event's sequence number.
    pub seq: u64,
    /// The command.
    pub command: Command,
}

impl Edit {
    /// The line of `edits.jsonl` (without the newline): fields in the order
    /// `frame, seq, kind, ...`, numbers in the shortest form that reads back.
    pub fn to_line(&self) -> String {
        let head = format!(r#"{{"frame":{},"seq":{},"kind":"#, self.frame.0, self.seq);
        let string = |s: &dyn fmt::Display| json_string(&s.to_string());
        match &self.command {
            Command::Event { target, payload } => match payload {
                EventPayload::Set(value) => format!(
                    r#"{head}"set","target":{},"value":{}}}"#,
                    string(target),
                    json_number(*value)
                ),
                EventPayload::Ramp { to, frames, curve } => format!(
                    r#"{head}"ramp","target":{},"to":{},"frames":{frames},"curve":{}}}"#,
                    string(target),
                    json_number(*to),
                    json_string(curve_name(*curve))
                ),
                EventPayload::Trigger => {
                    format!(r#"{head}"trigger","target":{}}}"#, string(target))
                }
            },
            Command::Edit { kind, address } => {
                let kind = match kind {
                    EditKind::Suspend => "suspend",
                    EditKind::Resume => "resume",
                };
                format!(r#"{head}"{kind}","address":{}}}"#, string(address))
            }
            Command::Swap { version } => format!(r#"{head}"swap","version":{version}}}"#),
        }
    }
}

pub(super) fn json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

fn json_number(value: f64) -> String {
    serde_json::to_string(&value).unwrap_or_default()
}

fn curve_name(curve: Curve) -> &'static str {
    match curve {
        Curve::Linear => "linear",
        _ => "unknown",
    }
}

/// A line of `edits.jsonl` as read.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Line {
    Set {
        frame: u64,
        seq: u64,
        target: String,
        value: f64,
    },
    Ramp {
        frame: u64,
        seq: u64,
        target: String,
        to: f64,
        frames: u64,
        curve: String,
    },
    Trigger {
        frame: u64,
        seq: u64,
        target: String,
    },
    Suspend {
        frame: u64,
        seq: u64,
        address: String,
    },
    Resume {
        frame: u64,
        seq: u64,
        address: String,
    },
    Swap {
        frame: u64,
        seq: u64,
        version: u64,
    },
}

impl Line {
    pub(super) fn edit(self) -> Result<Edit, String> {
        let port = |target: String| {
            target
                .parse::<PortAddress>()
                .map_err(|e| format!("target `{target}`: {e}"))
        };
        let instance = |address: String| {
            address
                .parse::<InstanceAddress>()
                .map_err(|e| format!("address `{address}`: {e}"))
        };
        let (frame, seq, command) = match self {
            Line::Set {
                frame,
                seq,
                target,
                value,
            } => (
                frame,
                seq,
                Command::Event {
                    target: port(target)?,
                    payload: EventPayload::Set(value),
                },
            ),
            Line::Ramp {
                frame,
                seq,
                target,
                to,
                frames,
                curve,
            } => {
                if curve != "linear" {
                    return Err(format!("unknown curve `{curve}`; expected \"linear\""));
                }
                (
                    frame,
                    seq,
                    Command::Event {
                        target: port(target)?,
                        payload: EventPayload::Ramp {
                            to,
                            frames,
                            curve: Curve::Linear,
                        },
                    },
                )
            }
            Line::Trigger { frame, seq, target } => (
                frame,
                seq,
                Command::Event {
                    target: port(target)?,
                    payload: EventPayload::Trigger,
                },
            ),
            Line::Suspend {
                frame,
                seq,
                address,
            } => (
                frame,
                seq,
                Command::Edit {
                    kind: EditKind::Suspend,
                    address: instance(address)?,
                },
            ),
            Line::Resume {
                frame,
                seq,
                address,
            } => (
                frame,
                seq,
                Command::Edit {
                    kind: EditKind::Resume,
                    address: instance(address)?,
                },
            ),
            Line::Swap {
                frame,
                seq,
                version,
            } => (frame, seq, Command::Swap { version }),
        };
        Ok(Edit {
            frame: Frame(frame),
            seq,
            command,
        })
    }
}
