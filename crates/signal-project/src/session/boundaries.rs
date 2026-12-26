//! The boundary outcomes a session records (ADR 0020): their file, and the
//! machine and device they came from.

use serde::{Deserialize, Serialize};
use signal_core::{Frame, InstanceAddress, LossCause, fnv1a64, fnv1a64_words};
use signal_engine::Provenance;
use signal_graph::ExecutionPlan;

use super::edits::{Command, Edit, json_string};
use super::{
    BOUNDARIES_FILE, BOUNDARY_DATA_FILE, SESSION_FILE, error, hex, json_message, parse_hex,
};
use crate::Diagnostic;

/// What a recorded run did at the due blocks of its latent modules
/// (`docs/session-format.md` §4a, M2.7-4).
#[derive(Clone, Debug, PartialEq)]
pub struct Boundaries {
    /// Every due block's outcome reached the recorder: an exact replay is
    /// possible.
    pub complete: bool,
    /// Delivered results were recorded with their data
    /// (`--record-boundary-data`).
    pub data: bool,
    /// Delivered outcomes recorded.
    pub delivered: u64,
    /// Missed outcomes recorded.
    pub missed: u64,
    /// When incomplete: outcomes the run had that the recorder did not get.
    pub lost: Option<u64>,
    /// When incomplete: why.
    pub reason: Option<String>,
    /// The outcomes, by (frame, instance).
    pub records: Vec<BoundaryRecord>,
}

/// One due block's outcome.
#[derive(Clone, Debug, PartialEq)]
pub struct BoundaryRecord {
    /// The due frame.
    pub frame: Frame,
    /// The latent instance.
    pub instance: InstanceAddress,
    /// Delivered (with its words, if recorded) or missed.
    pub outcome: BoundaryKind,
}

/// A due result's recorded outcome.
#[derive(Clone, Debug, PartialEq)]
pub enum BoundaryKind {
    /// Delivered.
    Delivered {
        /// The result's words, when the session records data.
        words: Option<Vec<f32>>,
        /// The FNV-1a 64 of the result's words
        /// ([`fnv1a64_words`](signal_core::fnv1a64_words), M2.7-8): always
        /// recorded now; `None` in a session written before hashes.
        fnv1a64: Option<u64>,
    },
    /// Missed: the module played silence for that block; with the cause of
    /// a lost result, when the run recorded one (M2.7-5).
    Missed(Option<LossCause>),
}

/// The machine a session was recorded on (`[machine]` of `session.toml`,
/// M2.7-8): with `[provenance]`'s build, what an exact replay that must
/// recompute results compares before it starts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    /// The CPU architecture (`std::env::consts::ARCH`, e.g. `aarch64`).
    pub cpu_arch: String,
    /// Every compute device the run used (a GPU adapter), in the order the
    /// driver lists them; none without one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub devices: Vec<Device>,
}

impl Machine {
    /// This machine, with `devices`.
    pub fn here(devices: Vec<Device>) -> Machine {
        Machine {
            cpu_arch: std::env::consts::ARCH.to_owned(),
            devices,
        }
    }
}

/// A compute device a run used: a GPU adapter as its backend describes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    /// The backend (e.g. `Metal`).
    pub backend: String,
    /// The adapter's name.
    pub name: String,
    /// The adapter's PCI vendor id (0 where the backend has none).
    pub vendor: u32,
    /// The adapter's PCI device id (0 where the backend has none).
    pub device_id: u32,
    /// The driver's name.
    pub driver: String,
    /// The driver's version or other information.
    pub driver_info: String,
}

/// The build and machine a replay runs on (M2.7-8), compared with the
/// recording's before an exact replay that must recompute results.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Here {
    /// The replaying build, as a render manifest records it.
    pub build: Provenance,
    /// The replaying machine, with the devices the replay will use.
    pub machine: Machine,
}

/// Whether any plan has a module with a declared latency.
pub(super) fn latent(plans: &[&ExecutionPlan]) -> bool {
    plans
        .iter()
        .any(|p| p.instances.iter().any(|i| i.descriptor.latency.is_some()))
}

/// The line of `boundaries.jsonl` of `record` (without the newline).
pub(super) fn boundary_line(record: &BoundaryRecord) -> String {
    let head = format!(
        r#"{{"frame":{},"instance":{},"outcome":"#,
        record.frame.0,
        json_string(&record.instance.to_string())
    );
    match &record.outcome {
        BoundaryKind::Missed(None) => format!(r#"{head}"missed"}}"#),
        BoundaryKind::Missed(Some(cause)) => {
            format!(r#"{head}"missed","cause":"{}"}}"#, cause.name())
        }
        BoundaryKind::Delivered { words, fnv1a64 } => {
            let mut line = format!(r#"{head}"delivered""#);
            if let Some(words) = words {
                line.push_str(&format!(r#","words":{}"#, words.len()));
            }
            if let Some(hash) = fnv1a64 {
                line.push_str(&format!(r#","fnv1a64":"{}""#, hex(*hash)));
            }
            line.push('}');
            line
        }
    }
}

/// A line of `boundaries.jsonl` as read.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BoundaryLineIn {
    pub(super) frame: u64,
    pub(super) instance: String,
    pub(super) outcome: String,
    #[serde(default)]
    pub(super) words: Option<u64>,
    #[serde(default)]
    pub(super) cause: Option<String>,
    #[serde(default)]
    pub(super) fnv1a64: Option<String>,
}

/// `[boundaries]` of `session.toml`.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BoundariesToml {
    pub(super) complete: bool,
    pub(super) data: bool,
    pub(super) delivered: u64,
    pub(super) missed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) lost: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) data_fnv1a64: Option<String>,
}

/// `boundaries.jsonl` (and `boundary-data.f32`) checked against `[boundaries]`,
/// the commands and the plans: each line a due-block outcome of a latent
/// instance of the version running at its frame, before the session's end,
/// ordered by (frame, instance), as many of each kind as `session.toml` says,
/// and the data exactly the words the lines name.
pub(super) fn load_boundaries(
    table: &BoundariesToml,
    text: &str,
    data: Option<&[u8]>,
    (edits, plans, frames): (&[(usize, Edit)], &[ExecutionPlan], Option<u64>),
) -> Result<Boundaries, Vec<Diagnostic>> {
    let at = |line: usize, message: String| error(BOUNDARIES_FILE, line, 1, message);
    let mut diagnostics = Vec::new();
    let swaps: Vec<(Frame, usize)> = edits
        .iter()
        .filter_map(|(_, e)| match e.command {
            Command::Swap { version } => Some((e.frame, version as usize)),
            _ => None,
        })
        .collect();
    // The words the lines name, checked against the data present before
    // anything is allocated for them: the parsed count is authoritative.
    let available = data.map_or(0, |d| d.len() / 4) as u64;
    let mut words_total = 0u64;
    let mut counts = Vec::new();
    let mut parsed = Vec::new();
    let mut previous: Option<(u64, String)> = None;
    let body = text.strip_suffix('\n').unwrap_or(text);
    for (i, line_text) in body.split('\n').enumerate().filter(|_| !body.is_empty()) {
        let line = i + 1;
        let read: BoundaryLineIn = match serde_json::from_str(line_text) {
            Ok(read) => read,
            Err(e) => {
                diagnostics.push(error(
                    BOUNDARIES_FILE,
                    line,
                    e.column().max(1),
                    json_message(&e),
                ));
                continue;
            }
        };
        let instance = match read.instance.parse::<InstanceAddress>() {
            Ok(instance) => instance,
            Err(e) => {
                diagnostics.push(at(line, format!("instance `{}`: {e}", read.instance)));
                continue;
            }
        };
        let key = (read.frame, read.instance.clone());
        if previous.as_ref().is_some_and(|p| key <= *p) {
            diagnostics.push(at(
                line,
                format!(
                    "(frame {}, {}) does not come after the previous line's; lines are ordered by frame, then instance",
                    read.frame, read.instance
                ),
            ));
        }
        previous = Some(key);
        if frames.is_some_and(|end| read.frame >= end) {
            diagnostics.push(at(
                line,
                format!("frame {} is at or after the session's end", read.frame),
            ));
        }
        let version = swaps
            .iter()
            .take_while(|(f, _)| f.0 <= read.frame)
            .last()
            .map_or(0, |&(_, v)| v);
        let is_latent = plans.get(version).is_some_and(|p| {
            p.instances
                .iter()
                .any(|i| i.address == instance && i.descriptor.latency.is_some())
        });
        if !is_latent {
            diagnostics.push(at(
                line,
                format!(
                    "{instance} is not a latent instance of version {version}, which runs at frame {}",
                    read.frame
                ),
            ));
        }
        let cause = match read.cause.as_deref().map(|c| (c, LossCause::from_name(c))) {
            None => None,
            Some((_, Some(cause))) if read.outcome == "missed" => Some(cause),
            Some((name, known)) => {
                diagnostics.push(at(
                    line,
                    match known {
                        None => format!("cause `{name}` is not a known cause"),
                        Some(_) => format!("cause `{name}` on a `{}` line", read.outcome),
                    },
                ));
                continue;
            }
        };
        // The result's hash (M2.7-8): 16 lowercase hex digits, on a
        // delivered line only.
        let fnv1a64 = match read.fnv1a64.as_deref() {
            None => None,
            Some(text) if read.outcome == "delivered" => match parse_hex(text) {
                Some(hash) => Some(hash),
                None => {
                    diagnostics.push(at(
                        line,
                        format!("fnv1a64 `{text}`: expected 16 lowercase hex digits"),
                    ));
                    continue;
                }
            },
            Some(_) => {
                diagnostics.push(at(line, format!("fnv1a64 on a `{}` line", read.outcome)));
                continue;
            }
        };
        let outcome = match (read.outcome.as_str(), read.words) {
            ("missed", None) => BoundaryKind::Missed(cause),
            ("delivered", None) => BoundaryKind::Delivered {
                words: None,
                fnv1a64,
            },
            ("delivered", Some(words)) if table.data => {
                match words_total.checked_add(words).filter(|&t| t <= available) {
                    Some(total) => words_total = total,
                    None => {
                        diagnostics.push(at(
                            line,
                            format!(
                                "words {words}: boundary-data.f32 holds {available} words, {} of them named by earlier lines",
                                words_total
                            ),
                        ));
                        continue;
                    }
                }
                counts.push((words as usize, line));
                BoundaryKind::Delivered {
                    words: Some(Vec::new()),
                    fnv1a64,
                }
            }
            ("delivered", Some(_)) => {
                diagnostics.push(at(
                    line,
                    "words, but session.toml says the session records no data".to_owned(),
                ));
                continue;
            }
            (other, _) => {
                diagnostics.push(at(
                    line,
                    format!(
                        "outcome `{other}`, with words {:?}; expected \"delivered\" (words only with data) or \"missed\"",
                        read.words
                    ),
                ));
                continue;
            }
        };
        parsed.push(BoundaryRecord {
            frame: Frame(read.frame),
            instance,
            outcome,
        });
    }
    let delivered = parsed
        .iter()
        .filter(|r| !matches!(r.outcome, BoundaryKind::Missed(_)))
        .count() as u64;
    let missed = parsed.len() as u64 - delivered;
    if diagnostics.is_empty() && (delivered != table.delivered || missed != table.missed) {
        diagnostics.push(error(
            SESSION_FILE,
            1,
            1,
            format!(
                "[boundaries] says {} delivered and {} missed; boundaries.jsonl has {delivered} and {missed}",
                table.delivered, table.missed
            ),
        ));
    }
    if let Some(data) = data {
        let hash = hex(fnv1a64(data));
        if table.data_fnv1a64.as_deref() != Some(hash.as_str()) {
            diagnostics.push(error(
                BOUNDARY_DATA_FILE,
                1,
                1,
                format!(
                    "the file's FNV-1a 64 is {hash}; session.toml records {}",
                    table.data_fnv1a64.as_deref().unwrap_or("none")
                ),
            ));
        } else if data.len() as u64 != words_total * 4 {
            diagnostics.push(error(
                BOUNDARY_DATA_FILE,
                1,
                1,
                format!(
                    "{} bytes; boundaries.jsonl names {words_total} words ({} bytes)",
                    data.len(),
                    words_total * 4
                ),
            ));
        } else if diagnostics.is_empty() {
            // Every count is within the data, and they add up to it.
            let words = data.as_chunks::<4>().0;
            let mut counts = counts.into_iter();
            let mut start = 0;
            for record in &mut parsed {
                if let BoundaryKind::Delivered {
                    words: Some(v),
                    fnv1a64,
                } = &mut record.outcome
                {
                    let (n, line) = counts.next().unwrap_or((0, 0));
                    let chunk = words.get(start..start + n).unwrap_or(&[]);
                    v.extend(chunk.iter().map(|&b| f32::from_le_bytes(b)));
                    start += n;
                    // M2.7-8: the recorded data is the result the run hashed.
                    let hash = fnv1a64_words(v);
                    if fnv1a64.is_some_and(|recorded| recorded != hash) {
                        diagnostics.push(at(
                            line,
                            format!(
                                "the {n} words of this line in boundary-data.f32 have FNV-1a 64 {}; the line records {}",
                                hex(hash),
                                fnv1a64.map(hex).unwrap_or_default()
                            ),
                        ));
                    }
                }
            }
        }
    }
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    Ok(Boundaries {
        complete: table.complete,
        data: table.data,
        delivered,
        missed,
        lost: table.lost,
        reason: table.reason.clone(),
        records: parsed,
    })
}
