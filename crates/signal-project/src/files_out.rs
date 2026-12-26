//! The device slots, and the files a render writes.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use signal_core::Registry;
use toml::Spanned;

use super::{Project, Retyped, device, model, retyped, slot};

/// ADR 0038 §3: the device slot `instance` writes, and the module its play
/// side plans as; `None` with the problems pushed. Only at the top of
/// `project.toml` (`root`).
pub(super) fn device_slot(
    instance: &str,
    device: &Spanned<model::DeviceSpec>,
    render: Option<&Spanned<String>>,
    root: bool,
    problems: &mut Vec<slot::Problem>,
) -> Option<(device::DeviceSlot, String)> {
    let at = device.span().start;
    let spec = device.get_ref();
    let mut fine = true;
    if !root {
        problems.push((
            at,
            format!(
                "{instance}: a device slot is a top-level instance of project.toml (ADR 0038 §3); a composite names none"
            ),
        ));
        fine = false;
    }
    let kind = spec.kind.as_ref().map_or("audio", |k| k.get_ref().as_str());
    if !["audio", device::DMX, device::OSC, device::MIDI].contains(&kind) {
        let at = spec.kind.as_ref().map_or(at, |k| k.span().start);
        problems.push((
            at,
            format!(
                "{instance}: device kind `{kind}` is not built; this version supplies `audio`, `dmx`, `osc` and `midi`"
            ),
        ));
        fine = false;
    }
    // ADR 0057 §2: a `dmx` slot plays named channels only.
    if kind == device::DMX {
        let discrete = matches!(
            spec.play.as_ref().map(Spanned::get_ref),
            Some(model::PlaySpec::Discrete(_))
        );
        if spec.capture.is_some() || !discrete {
            problems.push((
                at,
                format!(
                    "{instance}: a `dmx` slot plays its channels by name, `play = [\"red\", \"green\", …]`, and captures nothing"
                ),
            ));
            fine = false;
        }
    }
    if let (Some(_), Some(capture)) = (&spec.play, &spec.capture) {
        problems.push((
            capture.span().start,
            format!(
                "{instance}: a device slot that both plays and captures (one box, ADR 0038 §3) is not built yet; use one slot for each side"
            ),
        ));
        fine = false;
    }
    let role = match &spec.role {
        Some(role) if !device::valid_role(role.get_ref()) => {
            problems.push((
                role.span().start,
                format!(
                    "{instance}: invalid role `{}`; a role is [a-z][a-z0-9_]*",
                    role.get_ref()
                ),
            ));
            fine = false;
            String::new()
        }
        Some(role) => role.get_ref().clone(),
        None => signal_output::MAIN.to_owned(),
    };
    // ADR 0057 §1: an `osc` or `midi` slot captures values by name, and
    // plays nothing.
    if kind == device::OSC || kind == device::MIDI {
        let discrete = matches!(
            spec.capture.as_ref().map(Spanned::get_ref),
            Some(model::PlaySpec::Discrete(_))
        );
        if spec.play.is_some() || !discrete {
            problems.push((
                at,
                format!(
                    "{instance}: {} `{kind}` slot captures its values by name, `capture = [\"cutoff\", \"x\", …]`, and plays nothing",
                    if kind == device::OSC { "an" } else { "a" }
                ),
            ));
            fine = false;
        }
    }
    let mut ports = Vec::new();
    let module = match (&spec.play, &spec.capture) {
        (Some(play), _) => match play.get_ref() {
            model::PlaySpec::Layout(layout) => match device::planned_module(layout) {
                Ok(module) => Some(module.to_owned()),
                Err(reason) => {
                    problems.push((play.span().start, format!("{instance}: {reason}")));
                    None
                }
            },
            // ADR 0038 §2, §3: a discrete layout plans as a composite of
            // its ports on `std.device_out<N>`.
            model::PlaySpec::Discrete(names) => match device::discrete_problem(names) {
                Some(reason) => {
                    problems.push((play.span().start, format!("{instance}: {reason}")));
                    None
                }
                None => {
                    ports = names.clone();
                    Some(device::discrete_name(instance))
                }
            },
        },
        // ADR 0038 §7: a capture side plans as a source.
        (None, Some(capture)) => match capture.get_ref() {
            model::PlaySpec::Layout(layout) => match device::planned_source(layout) {
                Ok(module) => Some(module.to_owned()),
                Err(reason) => {
                    problems.push((capture.span().start, format!("{instance}: {reason}")));
                    None
                }
            },
            // ADR 0057 §1: named values, a control slot's composite.
            model::PlaySpec::Discrete(names) if kind == device::OSC || kind == device::MIDI => {
                // ADR 0057 §1: a `midi` slot's names are MIDI's vocabulary.
                let unknown = names
                    .iter()
                    .find(|n| kind == device::MIDI && !signal_output::midi::is_midi_name(n));
                let problem = match unknown {
                    Some(name) => Some(format!(
                        "`{name}` is not a MIDI value; a `midi` slot captures note_gate, note_key, note_velocity, bend, clock_position, clock_running, clock_tempo and cc0 … cc127"
                    )),
                    None => device::discrete_problem(names),
                };
                match problem {
                    Some(reason) => {
                        problems.push((capture.span().start, format!("{instance}: {reason}")));
                        None
                    }
                    None => {
                        ports = names.clone();
                        Some(device::discrete_name(instance))
                    }
                }
            }
            // ADR 0038 §2, §7: a discrete capture side, its channels by name.
            model::PlaySpec::Discrete(names) => match device::discrete_problem(names) {
                Some(reason) => {
                    problems.push((capture.span().start, format!("{instance}: {reason}")));
                    None
                }
                None => {
                    ports = names.clone();
                    Some(device::discrete_name(instance))
                }
            },
        },
        (None, None) => {
            problems.push((
                at,
                format!("{instance}: a device slot needs `play` or `capture`"),
            ));
            None
        }
    };
    // ADR 0038 §3: a capture side's render file, a WAV in the folder.
    if let Some(render) = render {
        let path = render.get_ref();
        let inside = !path.is_empty()
            && !path.starts_with('/')
            && !path.contains('\\')
            && path
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if spec.capture.is_none() {
            problems.push((
                render.span().start,
                format!("{instance}: `render` feeds a capture side; this slot only plays"),
            ));
            fine = false;
        } else if !inside || !path.to_ascii_lowercase().ends_with(".wav") {
            problems.push((
                render.span().start,
                format!(
                    "{instance}: render `{path}` is not a WAV file inside the project folder (a relative path ending in .wav)"
                ),
            ));
            fine = false;
        }
    }
    let module = module.filter(|_| fine)?;
    let slot = device::DeviceSlot {
        kind: kind.to_owned(),
        role,
        play: spec.play.as_ref().map(|p| match p.get_ref() {
            model::PlaySpec::Layout(layout) => layout.clone(),
            model::PlaySpec::Discrete(_) => device::DISCRETE.to_owned(),
        }),
        ports,
        capture: spec.capture.as_ref().map(|c| match c.get_ref() {
            model::PlaySpec::Layout(layout) => layout.clone(),
            model::PlaySpec::Discrete(_) => device::DISCRETE.to_owned(),
        }),
        render: render.map(|r| r.get_ref().clone()),
    };
    Some((slot, module))
}

/// The `render` files `project.toml`'s text names (ADR 0038 §3: a capture
/// slot's WAV, a project file), those that are safe relative paths, in
/// order, each once. Read without loading the project, so a folder that
/// does not load still packs them.
pub fn render_paths(text: &str) -> Vec<String> {
    let Ok(table) = text.parse::<toml::Table>() else {
        return Vec::new();
    };
    let Some(instances) = table.get("instances").and_then(toml::Value::as_table) else {
        return Vec::new();
    };
    let mut paths = BTreeSet::new();
    for entry in instances.values().filter_map(toml::Value::as_table) {
        let Some(path) = entry.get("render").and_then(toml::Value::as_str) else {
            continue;
        };
        let safe = !path.starts_with('/')
            && !path.contains('\\')
            && path
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if safe && path.to_ascii_lowercase().ends_with(".wav") && entry.contains_key("device") {
            paths.insert(path.to_owned());
        }
    }
    paths.into_iter().collect()
}

/// The auto ports an edit retyped (ADR 0045 phase 2): `before` and `after`
/// planned, their slots' auto ports compared ([`retyped`]); empty when either
/// does not plan, or neither holds a slot (no plan is made then).
pub fn retyped_by(before: &Project, after: &Project, registry: &Registry) -> Vec<Retyped> {
    let has_slots = |p: &Project| p.files.iter().any(|f| f.text.contains("slot"));
    if !has_slots(before) && !has_slots(after) {
        return Vec::new();
    }
    match (before.plan(registry), after.plan(registry)) {
        (Ok(b), Ok(a)) => retyped(&b.slots, &a.slots),
        _ => Vec::new(),
    }
}

/// A capture slot's `render` file (ADR 0038 §3) `relative` in the project
/// folder `dir`, reached through no link: every component, folders
/// included, is checked, so no file outside the folder is read (packed or
/// rendered). `Err` says why: a link on the way, or not a regular file.
pub fn render_file(dir: &Path, relative: &str) -> Result<PathBuf, String> {
    let mut path = dir.to_owned();
    for part in relative.split('/') {
        path.push(part);
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            return Err(format!(
                "`{relative}` is reached through a link; a render file lies in the project folder itself"
            ));
        }
    }
    if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
        Ok(path)
    } else {
        Err(format!("`{relative}` is not a regular file"))
    }
}

/// Whether a `load` value names a project (ADR 0037 §2): it contains `/` or
/// ends in `.signal`; every other value is a module reference.
pub fn is_project_path(load: &str) -> bool {
    load.contains('/') || load.ends_with(".signal")
}
