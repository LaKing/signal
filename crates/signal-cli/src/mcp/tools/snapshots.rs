//! The snapshot tools.

use serde_json::{Value, json};

use super::guards::{current_gains, guard_live_with};
use super::{Outcome, Refused, address, ask, bare, refused, text_arg};
use crate::mcp::Context;
use crate::mcp::gain;

// ---------------------------------------------------------------------------
// Snapshots (ADR 0041).

pub(super) fn snapshot_list(context: &Context, _: &Value) -> Outcome {
    let reply = bare(ask(context, json!({"type": "snapshot.list"}))?);
    let names: Vec<&str> = reply["snapshots"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["name"].as_str())
        .collect();
    let summary = match names.len() {
        0 => "no snapshots".to_owned(),
        n => format!("{n} snapshots: {}", names.join(", ")),
    };
    Ok((reply, summary))
}

pub(super) fn snapshot_save(context: &Context, arguments: &Value) -> Outcome {
    let mut message = json!({"type": "snapshot.save", "name": text_arg(arguments, "name")});
    if let Some(overwrite) = arguments.get("overwrite") {
        message["overwrite"] = overwrite.clone();
    }
    let reply = bare(ask(context, message)?);
    let summary = format!(
        "{} snapshot \"{}\" ({} values)",
        if reply["replaced"] == json!(true) {
            "replaced"
        } else {
            "saved"
        },
        reply["name"].as_str().unwrap_or(""),
        reply["count"]
    );
    Ok((reply, summary))
}

/// Checks restoring `values` (a snapshot's, or the undo snapshot's) as a
/// `commit` of each value of a control in snapshots (`docs/agent-interface.md`
/// "Safety"); `what` names it in a refusal.
fn guard_snapshot(context: &Context, values: &Value, what: &str) -> Result<(), Refused> {
    let describe = ask(context, json!({"type": "describe"}))?;
    let gains = current_gains(context)?;
    let mut reached = Vec::new();
    for control in describe["controls"].as_array().into_iter().flatten() {
        // Every control the values name is judged, including one left out
        // of snapshots (which the restore skips): a `snapshot.exclude` from
        // another client between this check and the restore can then only
        // narrow what is restored, never add an unchecked value.
        let Some(value) = control["address"].as_str().and_then(|a| values[a].as_f64()) else {
            continue;
        };
        let min = control["min"].as_f64().unwrap_or(f64::MIN);
        let max = control["max"].as_f64().unwrap_or(f64::MAX);
        let written = value.max(min).min(max);
        for port in control["ports"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            // Only a gain port is judged against the file, whose value the
            // gain table already holds (loaded once).
            if let Some(file) = gains.file_value(port)
                && !gain::commit_allowed(context.max_gain, written, file)
            {
                return Err(refused(format!(
                    "refused: restoring {what} would write {port} = {written} into project.toml, above --max-gain {} and above the file's {file}. Start `signal mcp` with a higher --max-gain to allow it.",
                    context.max_gain
                )));
            }
            reached.push((port.to_owned(), Some(written)));
        }
    }
    guard_live_with(context, gains, &reached)
}

fn restored_summary(reply: &Value, what: &str) -> String {
    let count = |key: &str| reply[key].as_array().map_or(0, Vec::len);
    format!(
        "restored {what}: {} values, {} written into project.toml, {} skipped, {} clamped; the values it replaced are the undo snapshot",
        reply["restored"],
        count("written"),
        count("skipped"),
        count("clamped")
    )
}

pub(super) fn snapshot_restore(context: &Context, arguments: &Value) -> Outcome {
    let name = text_arg(arguments, "name").trim().to_owned();
    // The snapshot as checked is the one restored: its `base` goes with the
    // restore, which a change in between makes a `conflict`.
    let list = ask(context, json!({"type": "snapshot.list"}))?;
    let snapshot = list["snapshots"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["name"] == json!(name))
        .cloned();
    if let Some(snapshot) = &snapshot {
        guard_snapshot(context, &snapshot["values"], &format!("\"{name}\""))?;
    }
    let reply = bare(ask(
        context,
        json!({"type": "snapshot.restore", "name": name, "base": list["base"], "transitionMs": arguments.get("transitionMs").cloned().unwrap_or(Value::Null)}),
    )?);
    let summary = restored_summary(&reply, &format!("\"{name}\""));
    Ok((reply, summary))
}

pub(super) fn snapshot_undo(context: &Context, arguments: &Value) -> Outcome {
    let list = ask(context, json!({"type": "snapshot.list"}))?;
    if list["undoValues"].is_object() {
        guard_snapshot(context, &list["undoValues"], "the undo snapshot")?;
    }
    let reply = bare(ask(
        context,
        json!({"type": "snapshot.undo", "base": list["base"], "transitionMs": arguments.get("transitionMs").cloned().unwrap_or(Value::Null)}),
    )?);
    let summary = restored_summary(&reply, "the undo snapshot");
    Ok((reply, summary))
}

pub(super) fn snapshot_exclude(context: &Context, arguments: &Value) -> Outcome {
    let address = address(arguments);
    let exclude = arguments
        .get("exclude")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let reply = bare(ask(
        context,
        json!({"type": "snapshot.exclude", "address": address, "exclude": exclude}),
    )?);
    let summary = format!(
        "{address} {} snapshots",
        if exclude {
            "is left out of"
        } else {
            "goes into"
        }
    );
    Ok((reply, summary))
}

pub(super) fn snapshot_transition(context: &Context, arguments: &Value) -> Outcome {
    let list = ask(context, json!({"type": "snapshot.list"}))?;
    let reply = bare(ask(
        context,
        json!({"type": "snapshot.transition", "ms": arguments["ms"], "base": list["base"]}),
    )?);
    let summary = format!("snapshot transition: {} ms", reply["ms"]);
    Ok((reply, summary))
}

pub(super) fn snapshot_move(context: &Context, arguments: &Value) -> Outcome {
    let list = ask(context, json!({"type": "snapshot.list"}))?;
    let reply = bare(ask(
        context,
        json!({"type": "snapshot.move", "name": text_arg(arguments, "name"), "to": arguments["to"], "base": list["base"]}),
    )?);
    let names: Vec<&str> = reply["snapshots"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["name"].as_str())
        .collect();
    let summary = format!(
        "moved \"{}\" to place {}: {}",
        reply["name"].as_str().unwrap_or(""),
        reply["index"],
        names.join(", ")
    );
    Ok((reply, summary))
}

pub(super) fn snapshot_delete(context: &Context, arguments: &Value) -> Outcome {
    let reply = bare(ask(
        context,
        json!({"type": "snapshot.delete", "name": text_arg(arguments, "name")}),
    )?);
    let summary = format!(
        "deleted snapshot \"{}\"",
        reply["name"].as_str().unwrap_or("")
    );
    Ok((reply, summary))
}
