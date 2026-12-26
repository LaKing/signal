//! Renders, panel checks and the library.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use signal_project::{Library, Project, located, read_sources};
use signal_ui::bindings::{MAIN_PANEL, check_project};
use signal_ui::project_ui;

use super::{Outcome, refused};
use crate::mcp::Context;
use crate::render::{RenderArgs, render_project};

/// The next free numbered folder `<out>/<prefix>-<n>`.
pub(super) fn numbered(out: &Path, prefix: &str) -> PathBuf {
    (1..)
        .map(|n| out.join(format!("{prefix}-{n}")))
        .find(|dir| !dir.exists())
        .unwrap_or_else(|| out.join(prefix))
}

pub(super) fn render(context: &Context, arguments: &Value) -> Outcome {
    let seconds = arguments
        .get("seconds")
        .and_then(Value::as_f64)
        .unwrap_or(2.0);
    let out = numbered(&context.out, "render");
    let args = RenderArgs {
        project: context.dir.clone(),
        seconds: Some(seconds),
        frames: None,
        out: out.clone(),
        seed: arguments.get("seed").and_then(Value::as_u64),
        sample_rate: None,
        block: 256,
        threads: 0,
        inputs: Vec::new(),
    };
    let rendered =
        render_project(&args, context.registry, context.setup).map_err(|f| refused(f.message()))?;
    let output = rendered.output;
    let wav = out.join("audio.wav");
    let summary = format!(
        "rendered {} frames to {} (offline, the project as written: no output ceiling applies, and nothing is played); audio_fnv1a64 {}",
        output["frames"],
        wav.display(),
        output["manifest"]["audio_fnv1a64"].as_str().unwrap_or("")
    );
    Ok((
        json!({
            "wav": wav.display().to_string(),
            "out": out.display().to_string(),
            "frames": output["frames"],
            "sampleRate": output["sample_rate"],
            "channels": output["channels"],
            "hashes": {
                "audio_fnv1a64": output["manifest"]["audio_fnv1a64"],
                "log_fnv1a64": output["manifest"]["log_fnv1a64"],
            },
            "manifest": output["manifest"],
            "metrics": output["metrics"],
            "warnings": output["warnings"],
            "outputCeiling": null,
            "played": false,
        }),
        summary,
    ))
}

// ---------------------------------------------------------------------------
// Checks and library.

pub(super) fn ui_check(context: &Context, _: &Value) -> Outcome {
    let dir = &context.dir;
    let project = Project::load(dir).map_err(|e| refused(e.to_string()))?;
    project.plan(context.registry).map_err(|diagnostics| {
        refused(
            located(dir, diagnostics)
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    })?;
    let checked = check_project(dir, &project, context.registry).map_err(refused)?;
    let diagnostics: Vec<String> = located(
        dir,
        checked
            .iter()
            .flat_map(|c| c.findings.iter().map(|f| f.diagnostic.clone()))
            .collect(),
    )
    .iter()
    .map(ToString::to_string)
    .collect();
    let failed = checked.iter().any(|c| c.failed());
    let panels: Vec<Value> = checked
        .iter()
        .map(|c| json!({"file": c.file, "controls": c.controls, "bindings": c.bindings}))
        .collect();
    let summary = if failed {
        format!("the panels have problems:\n{}", diagnostics.join("\n"))
    } else {
        format!("{} panels: ok", panels.len())
    };
    Ok((
        json!({
            "ok": !failed,
            "panels": panels,
            "generated": !project_ui(dir).join(MAIN_PANEL).is_file(),
            "diagnostics": diagnostics,
        }),
        summary,
    ))
}

pub(super) fn check(context: &Context, _: &Value) -> Outcome {
    let dir = &context.dir;
    let lines =
        |d: Vec<_>| -> Vec<String> { located(dir, d).iter().map(ToString::to_string).collect() };
    let loaded = match read_sources(dir) {
        Ok(files) => Project::from_sources_in(files, dir).map_err(lines),
        Err(e) => Err(vec![e.to_string()]),
    };
    let result = loaded.and_then(|project| {
        project
            .plan(context.registry)
            .map(|planned| lines(planned.warnings))
            .map_err(lines)
    });
    Ok(match result {
        Ok(warnings) => (
            json!({"ok": true, "diagnostics": [], "warnings": warnings}),
            format!("the project loads and plans ({} warnings)", warnings.len()),
        ),
        Err(diagnostics) => (
            json!({"ok": false, "diagnostics": diagnostics, "warnings": []}),
            format!("the project does not load:\n{}", diagnostics.join("\n")),
        ),
    })
}

pub(super) fn library(context: &Context, _: &Value) -> Outcome {
    let entries = signal_project::library_modules(context.registry)
        .map_err(|d| refused(format!("the built-in library does not load: {d:?}")))?;
    let summary = format!(
        "built-in library {}: {} composites",
        Library::VERSION,
        entries.len()
    );
    Ok((
        json!({
            "version": Library::VERSION,
            "composites": entries,
            "changelog": include_str!("../../../../signal-lib/CHANGELOG.md"),
        }),
        summary,
    ))
}
