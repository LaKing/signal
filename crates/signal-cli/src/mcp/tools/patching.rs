//! The tools that edit the project's files.

use serde_json::{Value, json};
use signal_project::patch::{self, Op};
use signal_project::{Library, Project, vendor};
use signal_ui::bindings::MAIN_PANEL;
use signal_ui::panel_write::sha256_hex;

use super::guards::{current_gains, guard_files, replaced, still_same_project};
use super::{Outcome, Refused, ask, bare, refused, sources, text_arg};
use crate::mcp::Context;

// ---------------------------------------------------------------------------
// Edit the graph.

pub(super) fn patch_tool(context: &Context, arguments: &Value) -> Outcome {
    let level = text_arg(arguments, "level").to_owned();
    let base = arguments
        .get("base")
        .and_then(Value::as_str)
        .map(str::to_owned);
    patch_ops(context, level, base, arguments["ops"].clone())
}

/// ADR 0037 §7 ("Safety"): every project a patch's slot ops would load
/// (`slot.add`, `slot.load`, `slot.restore` writing `load`) lies inside a
/// folder this server may load from (`--load-root`, the project's own).
fn loads_allowed(context: &Context, ops: &[Op]) -> Result<(), Refused> {
    let projects = patch::loads_of(ops)
        .into_iter()
        .filter(|load| load.contains('/') || load.ends_with(".signal"))
        .collect();
    projects_allowed(context, projects)
}

/// Every project path of `loads` lies inside a folder this server may load
/// a project from (`--load-root`, the project's own).
fn projects_allowed(context: &Context, loads: Vec<String>) -> Result<(), Refused> {
    match loads
        .into_iter()
        .find(|load| !project_allowed(context, load))
    {
        Some(load) => Err(not_loadable(&load)),
        None => Ok(()),
    }
}

/// Whether the project path `load` resolves inside a folder this server may
/// load a project from: resolved and checked whatever its form (`..`, a bare
/// name, a link), as include.rs reads it, from the project's folder. Nothing
/// is read; the path is only resolved (canonical, so no link escapes).
fn project_allowed(context: &Context, load: &str) -> bool {
    context
        .dir
        .join(load)
        .canonicalize()
        .is_ok_and(|path| context.load_roots.iter().any(|root| path.starts_with(root)))
}

/// The refusal of a project path not loadable here: one message whether the
/// path does not exist or lies outside the allowed folders, so a refusal
/// tells nothing about what exists outside them.
fn not_loadable(load: &str) -> Refused {
    refused(format!(
        "not loaded: `{load}` is no project folder inside the folders this server may load a project from (the project's own; add one with --load-root)"
    ))
}

/// The `patch` of `ops` (a JSON list) at `level`, gain-guarded and its
/// loads checked, as `patch` sends it.
fn patch_ops(context: &Context, level: String, base: Option<String>, ops_json: Value) -> Outcome {
    let file = if level.is_empty() {
        "project.toml".to_owned()
    } else {
        format!("composites/{level}.toml")
    };
    let files = sources(context)?;
    let Some(before) = files
        .iter()
        .find(|s| s.path == file)
        .map(|s| s.text.clone())
    else {
        return Err(refused(format!("the project has no composite `{level}`")));
    };
    let current = sha256_hex(before.as_bytes());
    let base = base.unwrap_or_else(|| current.clone());
    let ops: Vec<Op> = serde_json::from_value(ops_json.clone())
        .map_err(|e| refused(format!("invalid arguments: `ops`: {e}")))?;
    loads_allowed(context, &ops)?;
    // Nothing is judged while the files do not load (fail closed).
    current_gains(context)?;
    // Only the version checked is ever sent: another `base` is a conflict
    // here, as the server would answer.
    if base != current {
        return Err(Refused {
            message: format!("conflict: {file} changed since the version the patch names"),
            detail: json!({"code": "conflict", "level": level, "file": file, "base": current}),
        });
    }
    // The edited files, as the server would write them, for the gain check.
    {
        let project = Project::from_sources_in(files.clone(), &context.dir).ok();
        let order = |module: &str| -> Option<Vec<String>> {
            if let Some(order) = signal_project::library_parameters(module) {
                return Some(order);
            }
            if let Some(t) = context.registry.get(module) {
                return Some(
                    t.descriptor
                        .parameters
                        .iter()
                        .map(|p| p.name.to_owned())
                        .collect(),
                );
            }
            project
                .as_ref()
                .and_then(|p| p.composites.iter().find(|c| c.name == module))
                .map(|c| {
                    c.exports
                        .parameters
                        .iter()
                        .map(|e| e.name.clone())
                        .collect()
                })
        };
        let templates = signal_project::interface_templates(&files);
        // A project path is read only once it resolves inside the allowed
        // folders: any other is never read, and the patch is refused alike
        // whether it exists or not (no port name of it reaches a reply).
        let denied = std::cell::RefCell::new(None::<String>);
        let content = |load: &str| {
            let project_path = load.contains('/') || load.ends_with(".signal");
            if project_path && !project_allowed(context, load) {
                denied.borrow_mut().get_or_insert_with(|| load.to_owned());
                return None;
            }
            signal_project::content_names(project.as_ref(), &context.dir, load, context.registry)
        };
        // A panel file is read only when it is the project's own: one reached
        // through a link or leaving the folder is never read, and the patch
        // is refused alike whatever it holds.
        let foreign = std::cell::RefCell::new(None::<String>);
        let file_of = |path: &str| {
            // ADR 0046: a panel file (a slot's part, the main panel), read now.
            if path.starts_with("ui/") {
                return match signal_ui::read_own_file(&context.dir, path) {
                    Ok(text) => text,
                    Err(()) => {
                        foreign.borrow_mut().get_or_insert_with(|| path.to_owned());
                        None
                    }
                };
            }
            files
                .iter()
                .find(|s| s.path == path)
                .map(|s| s.text.clone())
        };
        let source = |load: &str| signal_project::inside::source(&files, load, context.registry);
        // ADR 0046 §8: what the panels bind on an instance, as the host reads it.
        let paths: Vec<String> = if level.is_empty() {
            vec![String::new()]
        } else {
            project
                .as_ref()
                .map(|p| p.instances_of(&level))
                .unwrap_or_default()
        };
        let ui = signal_ui::project_ui(&context.dir);
        let bound = |name: &str| signal_ui::parts::bound_on(&ui, &paths, name);
        let ctx = patch::Context {
            level: &level,
            module: &order,
            templates: &templates,
            content: &content,
            file: &file_of,
            source: &source,
            bound: &bound,
        };
        // A patch that cannot be simulated here is not sent (fail closed).
        let patched = patch::apply(&before, None, &ops, &ctx);
        if let Some(path) = foreign.take() {
            return Err(refused(format!(
                "not patched: {path} is not the project's own file (it is reached through a link, is a hard link, is no regular file, or leaves the project's folder); a patch reads and writes only the project's own presentation files"
            )));
        }
        if let Some(load) = denied.take() {
            return Err(not_loadable(&load));
        }
        let patched = patched.map_err(|e| refused(format!("{}: {}", e.code, e.message)))?;
        // ADR 0037 §7: whatever the ops (a slot op, an instance.add with
        // edits), a project the edited file newly includes or loads lies
        // inside the folders this server may load from, as for write_file.
        let before_projects = patch::projects_in(&before);
        let new = patch::projects_in(&patched.text)
            .into_iter()
            .filter(|p| !before_projects.contains(p))
            .collect();
        projects_allowed(context, new)?;
        // ADR 0037, editable insides: a slot's own inside the patch writes,
        // judged as write_file would judge it.
        let mut edited = replaced(files.clone(), &file, &patched.text);
        for change in &patched.files {
            // ADR 0046: a panel file plays nothing.
            if change.path.starts_with("ui/") {
                continue;
            }
            let was = change
                .before
                .as_deref()
                .map(patch::projects_in)
                .unwrap_or_default();
            if let Some(text) = &change.after {
                let new = patch::projects_in(text)
                    .into_iter()
                    .filter(|p| !was.contains(p))
                    .collect();
                projects_allowed(context, new)?;
                edited = replaced(edited, &change.path, text);
            } else {
                edited.retain(|s| s.path != change.path);
            }
        }
        guard_files(context, edited)?;
    }
    let reply = bare(ask(
        context,
        json!({"type": "patch", "level": level, "base": base, "ops": ops_json}),
    )?);
    let mut summary = format!(
        "patched {} ({} ops); new base {}",
        reply["file"].as_str().unwrap_or(&file),
        ops.len(),
        reply["base"].as_str().unwrap_or("")
    );
    for note in reply["notes"].as_array().into_iter().flatten() {
        summary.push_str(&format!("; {}", note.as_str().unwrap_or_default()));
    }
    Ok((reply, summary))
}

/// ADR 0037 §7: one slot op (`op` its JSON), at the arguments' `level`.
fn slot_op(context: &Context, arguments: &Value, mut op: Value) -> Outcome {
    let level = text_arg(arguments, "level").to_owned();
    let base = arguments
        .get("base")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let (Some(fields), Some(given)) = (op.as_object_mut(), arguments.as_object()) {
        for (key, value) in given {
            if key != "level" && key != "base" && key != "op" {
                fields.insert(key.clone(), value.clone());
            }
        }
    }
    patch_ops(context, level, base, json!([op]))
}

pub(super) fn slot_add(context: &Context, arguments: &Value) -> Outcome {
    slot_op(context, arguments, json!({"op": "slot.add"}))
}

pub(super) fn slot_load(context: &Context, arguments: &Value) -> Outcome {
    slot_op(context, arguments, json!({"op": "slot.load"}))
}

pub(super) fn slot_unload(context: &Context, arguments: &Value) -> Outcome {
    slot_op(context, arguments, json!({"op": "slot.unload"}))
}

pub(super) fn slot_map(context: &Context, arguments: &Value) -> Outcome {
    slot_op(context, arguments, json!({"op": "slot.map"}))
}

pub(super) fn slot_voices(context: &Context, arguments: &Value) -> Outcome {
    slot_op(context, arguments, json!({"op": "slot.voices"}))
}

pub(super) fn slot_interface(context: &Context, arguments: &Value) -> Outcome {
    slot_op(context, arguments, json!({"op": "slot.interface"}))
}

pub(super) fn slot_inside(context: &Context, arguments: &Value) -> Outcome {
    slot_op(context, arguments, json!({"op": "slot.inside"}))
}

pub(super) fn slot_ungroup(context: &Context, arguments: &Value) -> Outcome {
    slot_op(context, arguments, json!({"op": "slot.ungroup"}))
}

pub(super) fn slot_group(context: &Context, arguments: &Value) -> Outcome {
    slot_op(context, arguments, json!({"op": "slot.group"}))
}

pub(super) fn slot_make(context: &Context, arguments: &Value) -> Outcome {
    slot_op(context, arguments, json!({"op": "slot.make"}))
}

pub(super) fn schematic_move(context: &Context, arguments: &Value) -> Outcome {
    still_same_project(context)?;
    let mut message = json!({"type": "schematic.move", "level": text_arg(arguments, "level")});
    for key in ["instance", "x", "y", "moves"] {
        if let Some(value) = arguments.get(key) {
            message[key] = value.clone();
        }
    }
    let reply = bare(ask(context, message)?);
    let summary = format!(
        "moved in {}",
        reply["file"].as_str().unwrap_or("ui/schematic.toml")
    );
    Ok((reply, summary))
}

pub(super) fn vendor_tool(context: &Context, arguments: &Value) -> Outcome {
    let composite = text_arg(arguments, "composite");
    let name = arguments.get("as").and_then(Value::as_str);
    let read = ask(
        context,
        json!({"type": "file.read", "file": "project.toml"}),
    )?;
    // Nothing is judged while the files do not load, and what cannot be
    // prepared here is not sent (fail closed).
    current_gains(context)?;
    let prepared = vendor::prepare(&context.dir, composite, name, Library::builtin())
        .map_err(|e| refused(format!("not vendored: {e}")))?;
    guard_files(context, prepared.after())?;
    let mut message = json!({"type": "vendor", "composite": composite, "base": read["base"]});
    if let Some(name) = name {
        message["as"] = json!(name);
    }
    let reply = bare(ask(context, message)?);
    let summary = format!(
        "vendored {composite}: copied {}",
        reply["copied"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    );
    Ok((reply, summary))
}

// ---------------------------------------------------------------------------
// Edit text.

pub(super) fn written(reply: Value, file: &str) -> Outcome {
    let reply = bare(reply);
    let summary = format!(
        "wrote {file}{}; new base {}",
        if reply["created"] == json!(true) {
            " (created)"
        } else {
            ""
        },
        reply["base"].as_str().unwrap_or("")
    );
    Ok((reply, summary))
}

pub(super) fn write_pattern(context: &Context, arguments: &Value) -> Outcome {
    let name = text_arg(arguments, "name");
    let text = text_arg(arguments, "text");
    let file = format!("patterns/{name}.toml");
    guard_files(context, replaced(sources(context)?, &file, text))?;
    let reply = ask(
        context,
        json!({"type": "pattern.write", "name": name, "text": text, "base": arguments["base"]}),
    )?;
    written(reply, &file)
}

pub(super) fn write_panel(context: &Context, arguments: &Value) -> Outcome {
    still_same_project(context)?;
    let file = match text_arg(arguments, "file") {
        "" => MAIN_PANEL,
        file => file.strip_prefix("ui/").unwrap_or(file),
    };
    let mut message = json!({"type": "panel.write", "file": file, "html": arguments["html"], "base": arguments["base"]});
    // ADR 0047: the plate, only when given (absent keeps the file's).
    if let Some(plate) = arguments.get("plate") {
        message["plate"] = plate.clone();
    }
    let reply = ask(context, message)?;
    written(reply, &format!("ui/{file}"))
}

pub(super) fn write_file(context: &Context, arguments: &Value) -> Outcome {
    let file = text_arg(arguments, "file");
    let text = text_arg(arguments, "text");
    if let Some(name) = file
        .strip_prefix("patterns/")
        .and_then(|f| f.strip_suffix(".toml"))
    {
        let mut pattern = arguments.clone();
        pattern["name"] = json!(name);
        if let Some(fields) = pattern.as_object_mut() {
            fields.remove("file");
        }
        return write_pattern(context, &pattern);
    }
    if file.starts_with("ui/") {
        return Err(refused(
            "ui/ files are written with write_panel (a panel's <signal-panel> content) or schematic_move (positions)",
        ));
    }
    let files = sources(context)?;
    // ADR 0037 §7 ("Safety"): a project the text includes or loads into a
    // slot lies inside the folders this server may load from, as for a slot
    // op; one the file already names (the person's) is left as it is.
    let before = files
        .iter()
        .find(|f| f.path == file)
        .map(|f| patch::projects_in(&f.text))
        .unwrap_or_default();
    let new = patch::projects_in(text)
        .into_iter()
        .filter(|p| !before.contains(p))
        .collect();
    projects_allowed(context, new)?;
    guard_files(context, replaced(files, file, text))?;
    let reply = ask(
        context,
        json!({"type": "file.write", "file": file, "text": text, "base": arguments["base"]}),
    )?;
    written(reply, file)
}
