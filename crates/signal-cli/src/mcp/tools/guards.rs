//! What is checked before a tool acts: levels, bounds and the project meant.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use signal_project::SourceFile;
use signal_ui::panel_write::sha256_hex;

use super::{Refused, ask, instance_of, lock, refused, sources};
use crate::mcp::Context;
use crate::mcp::gain::{self, Gains, Live};

// ---------------------------------------------------------------------------
// The gain ceiling: the state before a change, and the check.

/// The live bases of `gains`' ports the running plan has (a `parameters`
/// stream's first frame), and the running project, which must be the files'
/// (no reload pending).
pub(super) fn live_gains(
    context: &Context,
    gains: &Gains,
) -> Result<BTreeMap<String, f64>, Refused> {
    let graph = ask(context, json!({"type": "graph"}))?;
    same_project(context, &graph)?;
    let files = graph.get("files").and_then(Value::as_object);
    for file in sources(context)?
        .iter()
        .filter(|s| s.path == "project.toml" || s.path.starts_with("composites/"))
    {
        let level = if file.path == "project.toml" {
            String::new()
        } else {
            file.path
                .trim_start_matches("composites/")
                .trim_end_matches(".toml")
                .to_owned()
        };
        let running = files.and_then(|f| f.get(&level)).and_then(Value::as_str);
        if running.is_some_and(|r| r != sha256_hex(file.text.as_bytes())) {
            return Err(refused(
                "the project is reloading (its files differ from what plays); try again in a moment",
            ));
        }
    }
    let describe = ask(context, json!({"type": "describe"}))?;
    let known: BTreeSet<&str> = describe["instances"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|i| i["parameters"].as_array().into_iter().flatten())
        .filter_map(|p| p["address"].as_str())
        .collect();
    let addresses: Vec<&str> = gains.addresses().filter(|a| known.contains(a)).collect();
    if addresses.is_empty() || describe["playing"] == json!(false) {
        // Nothing plays: the bases are the plan's.
        return Ok(BTreeMap::new());
    }
    let reply = ask(
        context,
        json!({"type": "subscribe", "stream": "parameters", "addresses": addresses, "rate": 60}),
    )?;
    let sub = reply["sub"].as_u64().unwrap_or(0) as u32;
    let until = Instant::now() + Duration::from_secs(3);
    let mut found = None;
    while found.is_none() && Instant::now() < until {
        let frames = lock(context).client.frames(sub);
        found = frames.iter().rev().find_map(|frame| {
            let values = frame.f64s();
            let bases: Vec<f64> = values.chunks(2).map(|pair| pair[0]).collect();
            (bases.len() == addresses.len() && bases.iter().all(|b| b.is_finite())).then_some(bases)
        });
        thread::sleep(Duration::from_millis(5));
    }
    unsubscribe(context, sub);
    let bases = found.ok_or_else(|| refused("the live gain is not known yet; try again"))?;
    Ok(addresses
        .into_iter()
        .map(str::to_owned)
        .zip(bases)
        .collect())
}

/// Refuses when the server no longer plays the folder this server names
/// (`graph.projectId`, the SHA-256 of its canonical path): attached, the
/// person can open another project in Signal.app, and every check here
/// reads the folder's files.
fn same_project(context: &Context, graph: &Value) -> Result<(), Refused> {
    if plays(&context.dir, graph) {
        Ok(())
    } else {
        Err(refused(format!(
            "refused: the server no longer plays {} (another project was opened); restart `signal mcp` for the project it plays",
            context.dir.display()
        )))
    }
}

/// Whether `graph` (a UI-protocol `graph` reply) is of the folder `dir`.
pub(crate) fn plays(dir: &Path, graph: &Value) -> bool {
    let id = sha256_hex(dir.as_os_str().as_encoded_bytes());
    graph.get("projectId").and_then(Value::as_str) == Some(id.as_str())
}

/// [`same_project`] for a change that no gain check covers (`write_panel`,
/// `schematic_move`, `transport`): attached only, since in process the
/// host plays this folder alone.
pub(super) fn still_same_project(context: &Context) -> Result<(), Refused> {
    if context.mode != "attached" {
        return Ok(());
    }
    let graph = ask(context, json!({"type": "graph"}))?;
    same_project(context, &graph)
}

/// A refusal because a project does not load and plan: code
/// `does-not-load`, as the UI protocol's, with its diagnostics.
fn does_not_load(message: String, why: &str) -> Refused {
    Refused {
        message,
        detail: json!({"code": "does-not-load", "diagnostics": why.lines().collect::<Vec<_>>()}),
    }
}

/// The gain ports of the project's files as they are now; refused when
/// they do not load and plan: no change is judged then (fail closed).
pub(super) fn current_gains(context: &Context) -> Result<Gains, Refused> {
    Gains::of(sources(context)?, Some(&context.dir), context.registry).map_err(|why| {
        does_not_load(
            format!(
                "refused: the project's files do not load and plan as they are now, so no change can be checked against --max-gain (fix the files first; `check` shows why):\n{why}"
            ),
            &why,
        )
    })
}

pub(super) fn unsubscribe(context: &Context, sub: u32) {
    let link = lock(context);
    link.client
        .send(&json!({"type": "unsubscribe", "sub": sub}));
    link.client.forget(sub);
}

/// Checks a change of live values (`set`, `ramp`, `commit`, `revert`,
/// `trigger`): `ports` reached, each with the base it gets (`None`: an
/// event, or a base that does not change).
pub(super) fn guard_live(
    context: &Context,
    ports: &[(String, Option<f64>)],
) -> Result<(), Refused> {
    let gains = current_gains(context)?;
    guard_live_with(context, gains, ports)
}

/// [`guard_live`] with the gains already read (one load of the files).
pub(super) fn guard_live_with(
    context: &Context,
    gains: Gains,
    ports: &[(String, Option<f64>)],
) -> Result<(), Refused> {
    let live_before = live_gains(context, &gains)?;
    let mut live = Live::default();
    for (port, value) in ports {
        match value {
            Some(value) if gains.is_gain(port) => {
                live.bases.insert(port.clone(), *value);
            }
            _ => {
                live.instances.insert(instance_of(port));
            }
        }
    }
    gain::check(context.max_gain, Some(&gains), &gains, &live_before, &live).map_err(refused)
}

/// Checks an edit of the files: `after`, the project's files as it would
/// leave them.
pub(super) fn guard_files(context: &Context, after: Vec<SourceFile>) -> Result<(), Refused> {
    let before = current_gains(context)?;
    let after = Gains::of(after, Some(&context.dir), context.registry).map_err(|why| {
        does_not_load(
            format!(
                "does-not-load: the project would not load and plan with this change, so nothing is written:\n{why}"
            ),
            &why,
        )
    })?;
    let live_before = live_gains(context, &before)?;
    gain::check(
        context.max_gain,
        Some(&before),
        &after,
        &live_before,
        &Live::default(),
    )
    .map_err(refused)
}

/// Checks a restart from the files (`transport` start, `session_start`):
/// every unsaved parameter goes back to the file's value, so each gain port
/// among them gets its file value (a lowered live gain is raised, as a
/// `revert` would raise it) and every other port's instance changes.
pub(super) fn guard_restart(context: &Context) -> Result<(), Refused> {
    let gains = current_gains(context)?;
    let describe = ask(context, json!({"type": "describe"}))?;
    let mut ports = Vec::new();
    for address in describe["unsaved"]["parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["address"].as_str())
    {
        for port in ports_of(context, address)? {
            let file = gains.file_value(&port);
            ports.push((port, file));
        }
    }
    guard_live(context, &ports)
}

/// The project's files with `path` holding `text`.
pub(super) fn replaced(mut files: Vec<SourceFile>, path: &str, text: &str) -> Vec<SourceFile> {
    files.retain(|s| s.path != path);
    files.push(SourceFile {
        path: path.to_owned(),
        text: text.to_owned(),
    });
    files
}

/// The ports a control or plan parameter address reaches (`describe`).
pub(super) fn ports_of(context: &Context, address: &str) -> Result<Vec<String>, Refused> {
    control_of(context, address).map(|(ports, _)| ports)
}

/// A control's range, `(min, max)`, and (ADR 0043) its value set.
#[derive(Clone, Debug, Default)]
pub(super) struct Bounds {
    pub(super) range: Option<(f64, f64)>,
    pub(super) values: Option<Vec<f64>>,
    /// How a value between `values` is read (`describe`'s `snap`).
    snap: signal_core::Snap,
}

impl Bounds {
    /// A control's bounds as `describe` gives them.
    pub(super) fn of(control: &Value) -> Bounds {
        Bounds {
            range: control["min"].as_f64().zip(control["max"].as_f64()),
            values: control["values"]
                .as_array()
                .map(|values| values.iter().filter_map(|v| v["value"].as_f64()).collect()),
            snap: match control["snap"].as_str() {
                Some("positive") => signal_core::Snap::Positive,
                _ => signal_core::Snap::Nearest,
            },
        }
    }
}

/// The ports `address` reaches and, for a control, its range (`min`,
/// `max`: a composite export's own range, ADR 0042, else the range its
/// ports share), which the server clamps every value it sends to.
pub(super) fn control_of(
    context: &Context,
    address: &str,
) -> Result<(Vec<String>, Bounds), Refused> {
    let describe = ask(context, json!({"type": "describe"}))?;
    let control = describe["controls"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["address"] == json!(address));
    Ok(match control {
        Some(control) => (
            control["ports"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Bounds::of(control),
        ),
        None => (vec![address.to_owned()], Bounds::default()),
    })
}

/// `value` as the server sends it: clamped to a control's range and (ADR
/// 0043) snapped to its values as its modules read them
/// ([`signal_core::snap_value`]).
pub(super) fn within(value: f64, bounds: &Bounds) -> f64 {
    let clamped = match bounds.range {
        Some((min, max)) if min <= max => value.max(min).min(max),
        _ => value,
    };
    match &bounds.values {
        Some(values) => {
            let entries: Vec<signal_core::ValueLabel> = values
                .iter()
                .map(|&value| signal_core::ValueLabel { value, label: "" })
                .collect();
            signal_core::snap_value(&entries, bounds.snap, clamped)
        }
        None => clamped,
    }
}
