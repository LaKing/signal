//! Sessions recorded and played again.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::guards::guard_restart;
use super::rendering::numbered;
use super::{Outcome, Refused, ask, lock, refused};
use crate::mcp::Context;
use crate::replay::{ReplayArgs, replay_session};

// ---------------------------------------------------------------------------
// Sessions.

pub(super) fn session_start(context: &Context, arguments: &Value) -> Outcome {
    let describe = ask(context, json!({"type": "describe"}))?;
    let unsaved = describe["unsaved"]["count"].as_u64().unwrap_or(0);
    if unsaved > 0 && arguments.get("discard") != Some(&json!(true)) {
        return Err(refused(format!(
            "{unsaved} parameters are unsaved: a session starts from the files at frame 0, so commit or revert them first, or pass `discard: true`"
        )));
    }
    // Discarded values go back to the files': checked as a revert is.
    guard_restart(context)?;
    let mut link = lock(context);
    let Some(control) = &link.control else {
        return Err(refused(
            "sessions need `signal mcp <project>` (not --attach)",
        ));
    };
    link.client = control.session_start().map_err(refused)?;
    Ok((
        json!({"recording": true, "frame": 0}),
        "recording a session from frame 0".to_owned(),
    ))
}

pub(super) fn session_stop(context: &Context, _: &Value) -> Outcome {
    // The run after the recorded one plays from the files, sending every
    // unsaved value back to the file's: checked as `session_start` and a
    // revert are (review 2026-11-01), so a lowered gain is never raised.
    // Refused, the recording goes on and nothing is lost: commit the
    // lowered value, then stop. Only where there is a session to stop.
    if lock(context).control.is_none() {
        return Err(refused(
            "sessions need `signal mcp <project>` (not --attach)",
        ));
    }
    guard_restart(context).map_err(|refusal| Refused {
        message: format!(
            "{}; nothing was stopped (a session goes on recording): commit the lowered value (its file then holds it), then session_stop",
            refusal.message
        ),
        detail: refusal.detail,
    })?;
    let folder = numbered(&context.out, "session");
    let mut link = lock(context);
    let Some(control) = &link.control else {
        return Err(refused(
            "sessions need `signal mcp <project>` (not --attach)",
        ));
    };
    let (client, written) = control.session_stop(&folder).map_err(refused)?;
    link.client = client;
    let summary = format!(
        "recorded {} frames into {}",
        written["frames"],
        written["session"].as_str().unwrap_or("")
    );
    Ok((written, summary))
}

/// The last session folder written under `out`.
fn last_session(out: &Path) -> Option<PathBuf> {
    (1..)
        .map(|n| out.join(format!("session-{n}")))
        .take_while(|dir| dir.exists())
        .last()
}

pub(super) fn replay(context: &Context, arguments: &Value) -> Outcome {
    let folder = match arguments.get("session").and_then(Value::as_str) {
        Some(session) => PathBuf::from(session),
        None => last_session(&context.out)
            .ok_or_else(|| refused("no session recorded yet: session_start, then session_stop"))?,
    };
    // A folder session_stop wrote holds `session/` and `captured.json`; any
    // other is a session directory itself.
    let (session, captured) = if folder.join("session").is_dir() {
        let captured = fs::read_to_string(folder.join("captured.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok());
        (folder.join("session"), captured)
    } else {
        (folder.clone(), None)
    };
    let out = numbered(&context.out, "replay");
    let args = ReplayArgs {
        session: session.clone(),
        out: Some(out.clone()),
        frames: None,
        threads: 0,
        ideal: false,
        trust_provenance: false,
        allow_incomplete: false,
    };
    let replayed =
        replay_session(&args, context.registry, context.setup).map_err(|f| refused(f.message()))?;
    let replay_hash = replayed.output["manifest"]["audio_fnv1a64"].clone();
    let recorded = captured
        .as_ref()
        .map_or(Value::Null, |c| c["capturedFnv1a64"].clone());
    // The capture is what the device got, held within the run's output
    // ceiling: the replay's audio is compared held the same way.
    let ceiling = captured.as_ref().and_then(|c| c["ceiling"].as_f64());
    let hash = match ceiling {
        Some(ceiling) => held_hash(&out.join("audio.wav"), ceiling)?,
        None => replay_hash.clone(),
    };
    let identical = !recorded.is_null() && recorded == hash;
    let summary = format!(
        "replayed {} frames: audio_fnv1a64 {}{}",
        replayed.output["frames"],
        hash.as_str().unwrap_or(""),
        if recorded.is_null() {
            String::new()
        } else if identical {
            ", identical to the recorded run".to_owned()
        } else {
            format!(", DIFFERENT from the recorded run's {recorded}")
        }
    );
    Ok((
        json!({
            "session": session.display().to_string(),
            "out": out.display().to_string(),
            "audio_fnv1a64": replay_hash,
            "heldFnv1a64": if ceiling.is_some() { hash } else { Value::Null },
            "ceiling": ceiling,
            "capturedFnv1a64": recorded,
            "identical": identical,
            "frames": replayed.output["frames"],
            "warnings": replayed.warnings,
        }),
        summary,
    ))
}

/// FNV-1a 64 of the replay's `audio.wav` with every sample held within
/// ±`ceiling` as the run's output adapter held it ([`signal_output::hold`]).
fn held_hash(wav: &Path, ceiling: f64) -> Result<Value, Refused> {
    let mut reader =
        hound::WavReader::open(wav).map_err(|e| refused(format!("{}: {e}", wav.display())))?;
    // The same f32 level the runner holds (`Runner::set_ceiling`).
    let level = Some(signal_output::ceiling_level(ceiling));
    let mut hasher = signal_core::Fnv1a64::new();
    let mut held = 0;
    for sample in reader.samples::<f32>() {
        let sample = sample.map_err(|e| refused(format!("{}: {e}", wav.display())))?;
        let sample = signal_output::hold(sample, level, &mut held);
        hasher.update(&sample.to_le_bytes());
    }
    Ok(json!(format!("{:016x}", hasher.finish())))
}
