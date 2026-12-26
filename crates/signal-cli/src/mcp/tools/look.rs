//! The tools that read: the project, its graph, modules and files.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::{Map, Value, json};
use signal_ui::panel_write::sha256_hex;

use super::guards::live_gains;
use super::{Outcome, address, ask, bare, instance_of, refused, sources, text_arg};
use crate::mcp::Context;
use crate::mcp::gain::Gains;

// ---------------------------------------------------------------------------
// Inspect.

pub(super) fn project_info(context: &Context, _: &Value) -> Outcome {
    let describe = ask(context, json!({"type": "describe"}))?;
    let graph = ask(context, json!({"type": "graph"}))?;
    let pong = ask(context, json!({"type": "ping"}))?;
    let gains = Gains::of(sources(context)?, Some(&context.dir), context.registry).ok();
    let live = match &gains {
        Some(gains) => live_gains(context, gains).unwrap_or_default(),
        None => BTreeMap::new(),
    };
    let instances = describe["instances"].as_array().map_or(0, Vec::len);
    let project = describe["project"].clone();
    let playing = describe["playing"] != json!(false);
    // ADR 0040: whether the folder's file system gives the writer lock now
    // (null when the folder cannot be opened).
    let writer_lock = signal_project::transaction::locks_work(&context.dir).ok();
    let structured = json!({
        "project": project,
        "dir": context.dir.display().to_string(),
        "sampleRate": describe["sampleRate"],
        "playing": playing,
        "frame": pong["frame"],
        "planVersion": describe["planVersion"],
        "mode": context.mode,
        "driver": context.driver,
        "maxGain": context.max_gain,
        "outputCeiling": context.ceiling,
        "readOnly": context.read_only,
        "writerLock": writer_lock,
        "out": context.out.display().to_string(),
        "files": graph["files"],
        "instances": instances,
        "controls": describe["controls"],
        "sinks": describe["sinks"],
        "unsaved": describe["unsaved"],
        "gain": gains.map(|g| g.report(&live, context.max_gain)).unwrap_or_default(),
    });
    let summary = format!(
        "{} at {} Hz, {}; {} primitive instances; {} ({} driver); max gain {}{}{}",
        project.as_str().unwrap_or("?"),
        describe["sampleRate"],
        if playing { "playing" } else { "stopped" },
        instances,
        context.mode,
        context.driver,
        context.max_gain,
        if context.read_only { "; read-only" } else { "" },
        if writer_lock == Some(false) {
            "; no writer lock on this volume now: writes go on unlocked (ADR 0040)"
        } else {
            ""
        }
    );
    Ok((structured, summary))
}

pub(super) fn graph(context: &Context, arguments: &Value) -> Outcome {
    let graph = bare(ask(context, json!({"type": "graph"}))?);
    let Some(level) = arguments.get("level").and_then(Value::as_str) else {
        let summary = format!(
            "{}: {} top-level instances, {} connections, {} composites",
            graph["project"].as_str().unwrap_or("?"),
            graph["top"]["instances"].as_array().map_or(0, Vec::len),
            graph["top"]["connections"].as_array().map_or(0, Vec::len),
            graph["composites"].as_object().map_or(0, Map::len)
        );
        return Ok((graph, summary));
    };
    let inside = if level.is_empty() {
        graph["top"].clone()
    } else {
        graph["composites"][level].clone()
    };
    if inside.is_null() {
        return Err(refused(format!("the project has no composite `{level}`")));
    }
    let summary = format!(
        "level `{level}`: {} instances, {} connections",
        inside["instances"].as_array().map_or(0, Vec::len),
        inside["connections"].as_array().map_or(0, Vec::len)
    );
    Ok((
        json!({
            "level": level,
            "planVersion": graph["planVersion"],
            "files": graph["files"],
            "inside": inside,
            "positions": graph["layout"]["positions"][level],
        }),
        summary,
    ))
}

pub(super) fn modules(context: &Context, arguments: &Value) -> Outcome {
    let reply = ask(context, json!({"type": "modules"}))?;
    let category = arguments.get("category").and_then(Value::as_str);
    let query = arguments
        .get("query")
        .and_then(Value::as_str)
        .map(str::to_lowercase);
    let keep = |entry: &&Value| {
        category.is_none_or(|c| entry["category"].as_str() == Some(c))
            && query.as_deref().is_none_or(|q| {
                entry["module"]
                    .as_str()
                    .is_some_and(|m| m.to_lowercase().contains(q))
                    || entry["description"]
                        .as_str()
                        .is_some_and(|d| d.to_lowercase().contains(q))
            })
    };
    let pick = |key: &str| -> Vec<Value> {
        reply[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter(keep)
            .cloned()
            .collect()
    };
    let (primitives, composites) = (pick("primitives"), pick("composites"));
    let summary = format!(
        "{} primitives, {} composites",
        primitives.len(),
        composites.len()
    );
    Ok((
        json!({"primitives": primitives, "composites": composites}),
        summary,
    ))
}

pub(super) fn describe_instance(context: &Context, arguments: &Value) -> Outcome {
    let address = address(arguments);
    let describe = ask(context, json!({"type": "describe"}))?;
    let inside = |a: &str| a == address || a.starts_with(&format!("{address}/"));
    let instances: Vec<Value> = describe["instances"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["address"].as_str().is_some_and(inside))
        .cloned()
        .collect();
    let controls: Vec<Value> = describe["controls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| {
            c["address"]
                .as_str()
                .is_some_and(|a| instance_of(a) == address)
        })
        .cloned()
        .collect();
    if instances.is_empty() {
        return Err(refused(format!(
            "the running project has no instance {address}"
        )));
    }
    let graph = ask(context, json!({"type": "graph"}))?;
    let entry = graph["top"]["instances"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|i| i["address"] == json!(address))
        .cloned()
        .unwrap_or(Value::Null);
    let summary = format!(
        "{address}: {} primitive instances, {} controls",
        instances.len(),
        controls.len()
    );
    Ok((
        json!({"address": address, "graph": entry, "instances": instances, "controls": controls}),
        summary,
    ))
}

pub(super) fn read_file(context: &Context, arguments: &Value) -> Outcome {
    let file = text_arg(arguments, "file");
    let reply = if let Some(name) = file
        .strip_prefix("patterns/")
        .and_then(|f| f.strip_suffix(".toml"))
    {
        ask(context, json!({"type": "pattern.read", "name": name}))?
    } else if file == "ui/schematic.toml" {
        let path = context.dir.join(file);
        let linked = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
        if linked(&context.dir.join("ui")) || linked(&path) {
            return Err(refused(format!("{file} is reached through a link")));
        }
        match signal_project::read_regular_to_string(&path) {
            Ok(text) => {
                json!({"file": file, "exists": true, "base": sha256_hex(text.as_bytes()), "text": text})
            }
            Err(_) => json!({"file": file, "exists": false, "base": null, "text": null}),
        }
    } else if let Some(panel) = file.strip_prefix("ui/") {
        ask(context, json!({"type": "panel.read", "file": panel}))?
    } else {
        ask(context, json!({"type": "file.read", "file": file}))?
    };
    let reply = bare(reply);
    let summary = if reply["exists"] == json!(true) {
        format!(
            "{file}: {} bytes, base {}",
            reply["text"].as_str().map_or(0, str::len),
            reply["base"].as_str().unwrap_or("")
        )
    } else {
        format!("{file} does not exist")
    };
    Ok((reply, summary))
}

pub(super) fn stats(context: &Context, _: &Value) -> Outcome {
    let reply = bare(ask(context, json!({"type": "stats"}))?);
    let summary = format!(
        "frame {}, {} clients, clipped {}",
        reply["frame"],
        reply["clients"].as_array().map_or(0, Vec::len),
        reply["clipped"]
    );
    Ok((reply, summary))
}
