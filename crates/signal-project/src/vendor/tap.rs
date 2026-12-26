//! The project's text with a vendored module in place of the library's.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

use toml_edit::{DocumentMut, Item, Value};

use super::VendorError;
use crate::transaction;
use crate::{COMPOSITES, SourceFile};

/// The files [`vendor`](crate::vendor::vendor) wrote, so that a failure can take them back: each
/// file is staged first ([`transaction::stage`]), each new file then linked
/// to its own name (a link never replaces a file), and each rewritten
/// project file renamed over its original last. On a failure the new files
/// are removed and the originals written back, each only while it still
/// holds exactly what vendoring wrote: a file edited meanwhile (by a
/// person's editor, which takes no lock) is left as it is.
pub(super) struct Written<'d> {
    pub(super) dir: &'d Path,
    /// A new file and the bytes written to it.
    pub(super) created: Vec<(PathBuf, Vec<u8>)>,
    /// A replaced file, its original text and the text written over it.
    pub(super) replaced: Vec<(PathBuf, String, String)>,
}

impl<'d> Written<'d> {
    pub(super) fn new(dir: &'d Path) -> Written<'d> {
        Written {
            dir,
            created: Vec::new(),
            replaced: Vec::new(),
        }
    }

    pub(super) fn apply(
        &mut self,
        copies: &[(String, String)],
        edits: &[(String, String)],
        files: &[SourceFile],
        samples: &[(String, Vec<u8>)],
    ) -> Result<(), VendorError> {
        // Each copy's folder (`composites/`, and for `vendor --slot`
        // `patterns/` and `ui/parts/`).
        let new = copies
            .iter()
            .map(|(path, text)| (path, text.as_bytes()))
            .chain(samples.iter().map(|(path, bytes)| (path, bytes.as_slice())));
        for (path, _) in new.clone() {
            if let Some(folder) = self.dir.join(path).parent() {
                fs::create_dir_all(folder).map_err(|error| VendorError::Io {
                    path: folder.to_owned(),
                    error,
                })?;
            }
        }
        let staging = |full: &Path, bytes: &[u8]| {
            transaction::stage(full, bytes).map_err(|error| VendorError::Io {
                path: full.to_owned(),
                error,
            })
        };
        // Every file staged first; a staged file not committed is removed
        // when dropped, on any return.
        let mut staged = Vec::new();
        for (path, bytes) in new {
            let full = self.dir.join(path);
            staged.push((staging(&full, bytes)?, full, path, bytes));
        }
        let mut replacing = Vec::new();
        for (path, text) in edits {
            let full = self.dir.join(path);
            replacing.push((staging(&full, text.as_bytes())?, full, path, text));
        }
        // The new files: a hard link fails if the name was taken meanwhile.
        for (file, full, path, text) in staged {
            file.create(&full).map_err(|error| match error.kind() {
                io::ErrorKind::AlreadyExists => VendorError::Exists(path.clone()),
                _ => VendorError::Io {
                    path: full.clone(),
                    error,
                },
            })?;
            self.created.push((full, text.to_vec()));
        }
        // The project's own files last, each replaced at once.
        for (file, full, path, text) in replacing {
            let original = files
                .iter()
                .find(|f| f.path == *path)
                .map(|f| f.text.clone())
                .unwrap_or_default();
            file.replace(&full).map_err(|error| VendorError::Io {
                path: full.clone(),
                error,
            })?;
            self.replaced.push((full, original, text.clone()));
        }
        Ok(())
    }

    /// Takes back what was written, as far as the file system lets it, and
    /// never over an edit made since it was written.
    pub(super) fn undo(&mut self) {
        let ours = |full: &Path, bytes: &[u8]| {
            transaction::current(full).is_ok_and(|now| now.as_deref() == Some(bytes))
        };
        for (full, original, text) in self.replaced.drain(..) {
            if ours(&full, text.as_bytes()) {
                let _ = transaction::write_atomic(&full, original.as_bytes());
            }
        }
        for (full, text) in self.created.drain(..) {
            if ours(&full, &text) {
                let _ = fs::remove_file(full);
            }
        }
    }
}

/// A project's root made a composite's text as the project planned inside
/// another (ADR 0035 §3, ADR 0038 §7): every play side's sink (`module`,
/// or a device slot's `play`) its tap, and without `[exports] outputs` the
/// one sink's channels exported from the tap; what to append to the text
/// for those exports (empty when they went into an `[exports]` table). A
/// discrete slot becomes `std.device_out_tap<N>`, its ports' wires moved to
/// `c1 … cN` and its ports exported by name, as an include plans it. A
/// capture side becomes its pass-through (`std.audio_in_pass`,
/// `std.audio_in_mono_pass`, `std.device_in_pass<N>`), each channel an
/// exported input `<slot>_<port>`, as an include plans it. Refused: a `dmx`
/// slot (a data sink has no tap), several sinks and no outputs named, a
/// capture input whose name is exported already. `what` names the project.
pub(super) fn tap_root(document: &mut DocumentMut, what: &str) -> Result<String, VendorError> {
    let invalid = |m: String| VendorError::InvalidName(m);
    // Each sink's exports: the exported name and the tap's output.
    let mut sinks: Vec<(String, Vec<(String, String)>)> = Vec::new();
    // A discrete slot's ports, `<slot>.<port>`, as the tap's `<slot>.c<k>`.
    let mut ports: BTreeMap<String, String> = BTreeMap::new();
    // The capture sides' inputs: the exported name and the pass's input.
    let mut capture_inputs: Vec<(String, String)> = Vec::new();
    let channel_exports = |channels: &[&str]| {
        channels
            .iter()
            .map(|c| ((*c).to_owned(), format!("{c}_out")))
            .collect::<Vec<_>>()
    };
    if let Some(instances) = document
        .get_mut("instances")
        .and_then(Item::as_table_like_mut)
    {
        for (instance, item) in instances.iter_mut() {
            let name = instance.get().to_owned();
            let Some(entry) = item.as_table_like_mut() else {
                continue;
            };
            if let Some(module) = entry.get_mut("module") {
                let Some(sink) = module.as_str().map(str::to_owned) else {
                    continue;
                };
                if let Some(tap) = crate::device::tap_of_sink(&sink) {
                    replace(module, tap);
                    let layout = crate::device::layout_of_sink(&sink).unwrap_or("stereo");
                    let channels = crate::device::layout_channels(layout).unwrap_or(&[]);
                    sinks.push((name, channel_exports(channels)));
                } else if let Some(pass) = crate::device::pass_of_source(&sink) {
                    // ADR 0038 §7: a source written as a module, its pass.
                    replace(module, &pass);
                    for port in source_outputs(&sink) {
                        capture_inputs
                            .push((format!("{name}_{port}"), format!("{name}.{port}_in")));
                    }
                }
                continue;
            }
            let Some(device) = entry.get("device") else {
                continue;
            };
            let names_of = |item: &Item| -> Vec<String> {
                item.as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let tap = if let Some(capture) = device.get("capture") {
                // ADR 0038 §7: its pass-through, its channels inputs.
                let (pass, channels) = if let Some(layout) = capture.as_str() {
                    let source = crate::device::planned_source(layout)
                        .map_err(|e| invalid(format!("{what}: `{name}`: {e}")))?;
                    let channels: Vec<(String, String)> = crate::device::layout_channels(layout)
                        .unwrap_or(&[])
                        .iter()
                        .map(|c| ((*c).to_owned(), (*c).to_owned()))
                        .collect();
                    (crate::device::pass_of_source(source), channels)
                } else {
                    let names = names_of(capture);
                    if let Some(problem) = crate::device::discrete_problem(&names) {
                        return Err(invalid(format!("{what}: `{name}`: {problem}")));
                    }
                    let mut channels = Vec::new();
                    for (k, port) in names.iter().enumerate() {
                        ports.insert(format!("{name}.{port}"), format!("{name}.c{}", k + 1));
                        channels.push((port.clone(), format!("c{}", k + 1)));
                    }
                    let pass = format!("std.device_in{}", names.len());
                    (crate::device::pass_of_source(&pass), channels)
                };
                let pass = pass.ok_or_else(|| {
                    invalid(format!(
                        "{what}: `{name}` captures what no pass-through takes"
                    ))
                })?;
                for (port, input) in channels {
                    capture_inputs.push((format!("{name}_{port}"), format!("{name}.{input}_in")));
                }
                pass
            } else if let Some(play) = device.get("play")
                && let Some(layout) = play.as_str()
            {
                let sink = crate::device::planned_module(layout)
                    .map_err(|e| invalid(format!("{what}: `{name}`: {e}")))?;
                let channels = crate::device::layout_channels(layout).unwrap_or(&[]);
                sinks.push((name, channel_exports(channels)));
                crate::device::tap_of_sink(sink)
                    .unwrap_or("std.audio_tap")
                    .to_owned()
            } else if let Some(play) = device.get("play") {
                // ADR 0038 §2, §7: a discrete slot, its ports by name.
                if device.get("kind").and_then(Item::as_str) == Some(crate::device::DMX) {
                    return Err(invalid(format!(
                        "{what}: `{name}` sends data to the machine (a `dmx` slot), which a project inside another cannot (ADR 0057 §1)"
                    )));
                }
                let names = names_of(play);
                if let Some(problem) = crate::device::discrete_problem(&names) {
                    return Err(invalid(format!("{what}: `{name}`: {problem}")));
                }
                let mut exports = Vec::new();
                for (k, port) in names.iter().enumerate() {
                    ports.insert(format!("{name}.{port}"), format!("{name}.c{}", k + 1));
                    exports.push((port.clone(), format!("c{}_out", k + 1)));
                }
                let width = names.len();
                sinks.push((name, exports));
                format!("std.device_out_tap{width}")
            } else {
                continue;
            };
            let tap = tap.as_str();
            entry.remove("device");
            // A capture slot's offline `render` file feeds a source only.
            entry.remove("render");
            if let Some(table) = item.as_inline_table_mut() {
                let mut rebuilt = toml_edit::InlineTable::new();
                rebuilt.insert("module", Value::from(tap));
                for (k, v) in table.iter() {
                    rebuilt.insert(k, v.clone());
                }
                rebuilt.fmt();
                *table = rebuilt;
            } else if let Some(entry) = item.as_table_like_mut() {
                entry.insert("module", toml_edit::value(tap));
            }
        }
    }
    retarget_ports(document, &ports);
    let exported = |key: &str, name: &str| {
        document
            .get("exports")
            .and_then(|e| e.get(key))
            .and_then(Item::as_table_like)
            .is_some_and(|t| t.contains_key(name))
    };
    if let Some((name, _)) = capture_inputs.iter().find(|(n, _)| {
        ["inputs", "outputs", "parameters"]
            .iter()
            .any(|k| exported(k, n))
    }) {
        return Err(invalid(format!(
            "{what}: `{name}` is exported already, and a capture side becomes that input inside another project (ADR 0038 §7); rename the export"
        )));
    }
    let has_outputs = document
        .get("exports")
        .and_then(|e| e.get("outputs"))
        .is_some();
    let outputs = if has_outputs || sinks.is_empty() {
        None
    } else {
        let [(sink, channels)] = sinks.as_slice() else {
            return Err(invalid(format!(
                "{what} has several sinks: name its outputs in its [exports] first"
            )));
        };
        let mut outputs = toml_edit::InlineTable::new();
        for (export, port) in channels {
            outputs.insert(export, Value::from(format!("{sink}.{port}")));
        }
        Some(outputs)
    };
    let mut appended = String::new();
    if let Some(table) = document
        .get_mut("exports")
        .and_then(Item::as_table_like_mut)
    {
        if let Some(outputs) = outputs {
            table.insert("outputs", Item::Value(Value::InlineTable(outputs)));
        }
        if !capture_inputs.is_empty() {
            if table.get("inputs").is_none() {
                table.insert(
                    "inputs",
                    Item::Value(Value::InlineTable(toml_edit::InlineTable::new())),
                );
            }
            if let Some(inputs) = table.get_mut("inputs").and_then(Item::as_table_like_mut) {
                for (name, to) in &capture_inputs {
                    inputs.insert(name, toml_edit::value(to.as_str()));
                }
            }
            if let Some(inputs) = table
                .get_mut("inputs")
                .and_then(Item::as_value_mut)
                .and_then(Value::as_inline_table_mut)
            {
                inputs.fmt();
            }
        }
        return Ok(appended);
    }
    if outputs.is_some() || !capture_inputs.is_empty() {
        appended.push_str("\n[exports]\n");
    }
    if !capture_inputs.is_empty() {
        let mut inputs = toml_edit::InlineTable::new();
        for (name, to) in &capture_inputs {
            inputs.insert(name, Value::from(to.as_str()));
        }
        inputs.fmt();
        appended.push_str(&format!("inputs = {inputs}\n"));
    }
    if let Some(mut outputs) = outputs {
        outputs.fmt();
        appended.push_str(&format!("outputs = {outputs}\n"));
    }
    Ok(appended)
}

/// Moves every wire end, exported output and exported input that `ports`
/// maps (`<slot>.<port>` of a discrete slot) to the tap's or pass's port.
fn retarget_ports(document: &mut DocumentMut, ports: &BTreeMap<String, String>) {
    if ports.is_empty() {
        return;
    }
    let mut move_end = |value: &mut Value| {
        if let Some(new) = value.as_str().and_then(|v| ports.get(v)) {
            let decor = value.decor().clone();
            *value = Value::from(new.as_str());
            *value.decor_mut() = decor;
        }
    };
    if let Some(connections) = document
        .get_mut("wiring")
        .and_then(|w| w.get_mut("connections"))
        .and_then(Item::as_array_mut)
    {
        for connection in connections.iter_mut() {
            if let Some(table) = connection.as_inline_table_mut() {
                for key in ["from", "to"] {
                    if let Some(end) = table.get_mut(key) {
                        move_end(end);
                    }
                }
            }
        }
    }
    if let Some(outputs) = document
        .get_mut("exports")
        .and_then(|e| e.get_mut("outputs"))
        .and_then(Item::as_table_like_mut)
    {
        for (_, item) in outputs.iter_mut() {
            if let Some(value) = item.as_value_mut() {
                move_end(value);
            }
        }
    }
    if let Some(inputs) = document
        .get_mut("exports")
        .and_then(|e| e.get_mut("inputs"))
        .and_then(Item::as_table_like_mut)
    {
        for (_, item) in inputs.iter_mut() {
            match item.as_value_mut() {
                Some(Value::Array(targets)) => targets.iter_mut().for_each(&mut move_end),
                Some(value) => move_end(value),
                None => {}
            }
        }
    }
}

/// What a module of a copied project plans as inside another (ADR 0035 §3,
/// ADR 0038 §7): a sink's tap or a source's pass-through; `None` for any
/// other module.
fn planned_inside(module: &str) -> Option<String> {
    if let Some(tap) = crate::device::tap_of_sink(module) {
        return Some(tap.to_owned());
    }
    if let Some(width) = module
        .strip_prefix("std.device_out")
        .and_then(|w| w.parse::<usize>().ok())
    {
        return Some(format!("std.device_out_tap{width}"));
    }
    crate::device::pass_of_source(module)
}

/// The signal outputs of capture source `module`, in order.
fn source_outputs(module: &str) -> Vec<String> {
    match module {
        crate::device::STEREO_SOURCE => vec!["l".to_owned(), "r".to_owned()],
        crate::device::MONO_SOURCE => vec!["m".to_owned()],
        other => {
            let width = other
                .strip_prefix("std.device_in")
                .or_else(|| other.strip_prefix("std.control_in"))
                .and_then(|w| w.parse::<usize>().ok())
                .unwrap_or(0);
            (1..=width).map(|k| format!("c{k}")).collect()
        }
    }
}

/// A copied project's own composites as an include plans them (ADR 0035
/// §3, ADR 0038 §7): each sink its tap, each capture source its
/// pass-through, before their texts are compared with the host's (an
/// identical file is reused). A text with neither is kept byte for byte; a
/// data sink (`std.data_out<N>`, no tap) is refused.
pub(super) fn tap_composites(files: Vec<SourceFile>) -> Result<Vec<SourceFile>, VendorError> {
    files
        .into_iter()
        .map(|mut file| {
            if !file.path.starts_with(&format!("{COMPOSITES}/")) {
                return Ok(file);
            }
            let mut document = parse(&file.path, &file.text)?;
            let mut changed = false;
            if let Some(instances) = document
                .get_mut("instances")
                .and_then(Item::as_table_like_mut)
            {
                for (name, entry) in instances.iter_mut() {
                    let Some(module) = entry.as_table_like_mut().and_then(|e| e.get_mut("module"))
                    else {
                        continue;
                    };
                    let Some(old) = module.as_str().map(str::to_owned) else {
                        continue;
                    };
                    if old.starts_with("std.data_out") {
                        return Err(VendorError::InvalidName(format!(
                            "{}: `{}` sends data to the machine (`{old}`), which a project inside another cannot (ADR 0057 §1)",
                            file.path,
                            name.get()
                        )));
                    }
                    if let Some(new) = planned_inside(&old) {
                        replace(module, &new);
                        changed = true;
                    }
                }
            }
            if changed {
                file.text = document.to_string();
            }
            Ok(file)
        })
        .collect()
}

pub(super) fn parse(path: &str, text: &str) -> Result<DocumentMut, VendorError> {
    text.parse()
        .map_err(|e: toml_edit::TomlError| VendorError::Syntax {
            path: path.to_owned(),
            message: e.message().trim().to_owned(),
        })
}

/// Rewrites every instance's `module`, and a slot's local `load`, that
/// `renamed` maps; whether any was. A nested slot's `load` names a
/// composite as `module` does: left alone, it would resolve the host's file
/// of that name (the audit of 2026-11-15).
pub(super) fn rewrite(document: &mut DocumentMut, renamed: &BTreeMap<String, String>) -> bool {
    let Some(instances) = document
        .get_mut("instances")
        .and_then(Item::as_table_like_mut)
    else {
        return false;
    };
    let mut changed = false;
    for (_, entry) in instances.iter_mut() {
        let Some(entry) = entry.as_table_like_mut() else {
            continue;
        };
        for key in ["module", "load"] {
            let Some(item) = entry.get_mut(key) else {
                continue;
            };
            if let Some(new) = item.as_str().and_then(|m| renamed.get(m)) {
                let new = new.clone();
                replace(item, &new);
                changed = true;
            }
        }
    }
    changed
}

/// Replaces a string value's text, keeping the spacing around it.
pub(super) fn replace(item: &mut Item, text: &str) {
    if let Some(value) = item.as_value_mut() {
        let decor = value.decor().clone();
        *value = Value::from(text);
        *value.decor_mut() = decor;
    }
}
