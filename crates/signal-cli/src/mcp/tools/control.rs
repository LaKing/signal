//! The tools that play: parameters, triggers, the transport and commits.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use signal_project::Project;

use super::guards::{
    Bounds, control_of, current_gains, guard_live, guard_restart, ports_of, still_same_project,
    within,
};
use super::{Outcome, address, ask, bare, refused, sources, text_arg};
use crate::mcp::Context;
use crate::mcp::gain;

// ---------------------------------------------------------------------------
// Play and adjust.

fn acked(reply: Value, what: String) -> Outcome {
    let summary = format!(
        "{what}: {} at frame {}",
        reply["outcome"].as_str().unwrap_or("?"),
        reply["frame"]
    );
    Ok((bare(reply), summary))
}

pub(super) fn set_parameter(context: &Context, arguments: &Value) -> Outcome {
    let address = address(arguments);
    let value = arguments["value"].as_f64().unwrap_or(0.0);
    let (ports, range) = control_of(context, &address)?;
    // Judged as sent: clamped to the control's range.
    let sent = within(value, &range);
    guard_live(
        context,
        &ports
            .into_iter()
            .map(|p| (p, Some(sent)))
            .collect::<Vec<_>>(),
    )?;
    let reply = ask(
        context,
        json!({"type": "set", "address": address, "value": value}),
    )?;
    acked(reply, format!("set {address} to {value}"))
}

pub(super) fn ramp_parameter(context: &Context, arguments: &Value) -> Outcome {
    let address = address(arguments);
    let to = arguments["to"].as_f64().unwrap_or(0.0);
    let (ports, range) = control_of(context, &address)?;
    let sent = within(to, &range);
    guard_live(
        context,
        &ports
            .into_iter()
            .map(|p| (p, Some(sent)))
            .collect::<Vec<_>>(),
    )?;
    let mut message = json!({"type": "ramp", "address": address, "to": to});
    for key in ["ms", "frames"] {
        if let Some(value) = arguments.get(key) {
            message[key] = value.clone();
        }
    }
    let reply = ask(context, message)?;
    acked(reply, format!("ramp {address} to {to}"))
}

pub(super) fn trigger(context: &Context, arguments: &Value) -> Outcome {
    let address = address(arguments);
    guard_live(context, &[(address.clone(), None)])?;
    let reply = ask(context, json!({"type": "trigger", "address": address}))?;
    acked(reply, format!("trigger {address}"))
}

pub(super) fn transport(context: &Context, arguments: &Value) -> Outcome {
    let action = text_arg(arguments, "action");
    still_same_project(context)?;
    if action == "start" {
        guard_restart(context)?;
    }
    if action != "tempo" {
        let kind = if action == "start" {
            "transport.play"
        } else {
            "transport.stop"
        };
        let reply = bare(ask(context, json!({"type": kind}))?);
        let summary = if reply["playing"] == json!(true) {
            "playing from frame 0".to_owned()
        } else {
            "stopped".to_owned()
        };
        return Ok((reply, summary));
    }
    let Some(bpm) = arguments.get("bpm").and_then(Value::as_f64) else {
        return Err(refused("tempo needs `bpm`"));
    };
    let describe = ask(context, json!({"type": "describe"}))?;
    let targets = tempo_targets(&describe);
    if targets.controls.is_empty() {
        let mut why = Vec::new();
        if !targets.skipped.is_empty() {
            why.push(format!(
                "a connection drives {} (a value set by hand would not be what plays)",
                targets.skipped.join(", ")
            ));
        }
        if !targets.unreached.is_empty() {
            why.push(format!(
                "no top-level control reaches {} (export it from its composite)",
                targets.unreached.join(", ")
            ));
        }
        return Err(refused(if targets.transports.is_empty() {
            "the project has no transport (no std.transport and no std.playhead, as in lib.transport): it has no tempo to set".to_owned()
        } else {
            format!("no tempo to set: {}", why.join("; "))
        }));
    }
    let addresses: Vec<String> = targets.controls.iter().map(|(a, _)| a.clone()).collect();
    guard_live(
        context,
        &targets
            .controls
            .iter()
            .flat_map(|(_, ports)| ports.iter().map(|p| (p.clone(), Some(bpm))))
            .collect::<Vec<_>>(),
    )?;
    let ms = arguments.get("ms").and_then(Value::as_f64).unwrap_or(0.0);
    // One stamp for every target, so several transports change on the same
    // frame and stay in step (a playhead integrates its bpm: changes a block
    // apart would leave them a lasting phase apart). The stamp is ahead of
    // the current frame by enough for every request to arrive before it:
    // `TEMPO_LEAD_S` for each target, and once more, or the controller's
    // latency (`pong.latency`, two device buffers) instead of that once
    // more when it is longer, so a large device buffer does not make the
    // later targets late.
    let rate = describe["sampleRate"]
        .as_f64()
        .filter(|r| *r >= 1.0)
        .unwrap_or(48_000.0);
    let pong = ask(context, json!({"type": "ping"}))?;
    let now = pong["frame"].as_u64().unwrap_or(0);
    let latency = pong["latency"].as_u64().unwrap_or(0);
    let per_target = (TEMPO_LEAD_S * rate).ceil() as u64;
    let at = now + per_target.max(latency) + per_target * addresses.len() as u64;
    let mut acks = Vec::new();
    for address in &addresses {
        let message = if ms > 0.0 {
            json!({"type": "ramp", "address": address, "to": bpm, "ms": ms, "at": at})
        } else {
            json!({"type": "set", "address": address, "value": bpm, "at": at})
        };
        acks.push(bare(ask(context, message)?));
    }
    let late: Vec<String> = addresses
        .iter()
        .zip(&acks)
        .filter(|(_, ack)| ack["late"] == json!(true))
        .map(|(a, _)| a.clone())
        .collect();
    let mut summary = format!("tempo {bpm} bpm on {} at frame {at}", addresses.join(", "));
    if !late.is_empty() {
        summary.push_str(&format!(
            "; late (applied after frame {at}, so out of step): {}",
            late.join(", ")
        ));
    }
    if !targets.skipped.is_empty() {
        summary.push_str(&format!(
            "; skipped (wired): {}",
            targets.skipped.join(", ")
        ));
    }
    if !targets.unreached.is_empty() {
        summary.push_str(&format!(
            "; not reached by a top-level control: {}",
            targets.unreached.join(", ")
        ));
    }
    Ok((
        json!({
            "bpm": bpm,
            "at": at,
            "addresses": addresses,
            "skipped": targets.skipped,
            "unreached": targets.unreached,
            "late": late,
            "acks": acks,
        }),
        summary,
    ))
}

/// How far ahead of the current frame `transport` `tempo` stamps its
/// changes, in seconds for each target and once more (all on one frame).
const TEMPO_LEAD_S: f64 = 0.05;

/// The modules whose `bpm` is a project's tempo: the tick clock and the
/// playhead (`lib.transport` is a std.playhead, ADR 0033).
pub(super) const TEMPO_MODULES: [&str; 2] = ["std.transport", "std.playhead"];

/// What `transport` `tempo` sets in a `describe` message, by the rule
/// Space's `transport.toggle` follows for `run` (ADR 0039 §6,
/// `ui/lib/transport-toggle.js`).
pub(super) struct TempoTargets {
    /// The `bpm` parameter ports of every std.transport and std.playhead.
    transports: Vec<String>,
    /// The top-level controls (`describe.controls`) whose ports reach one
    /// and that no connection drives, in `describe`'s order, each with its
    /// ports: every one is set, so several transports stay in step.
    pub(super) controls: Vec<(String, Vec<String>)>,
    /// The controls that reach one but are `modulated` (a connection drives
    /// them: a value set by hand would not be what plays).
    pub(super) skipped: Vec<String>,
    /// The transports' bpm ports no top-level control reaches (inside a
    /// composite that does not export it): never set.
    unreached: Vec<String>,
    /// Each reached bpm port's control: its address and live base.
    pub(super) reach: BTreeMap<String, (String, Value)>,
}

pub(super) fn tempo_targets(describe: &Value) -> TempoTargets {
    let transports: Vec<String> = describe["instances"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| TEMPO_MODULES.iter().any(|m| i["module"] == json!(m)))
        .filter_map(bpm_port)
        .collect();
    let mut controls = Vec::new();
    let mut skipped = Vec::new();
    let mut reach = BTreeMap::new();
    for control in describe["controls"].as_array().into_iter().flatten() {
        let Some(address) = control["address"].as_str() else {
            continue;
        };
        let ports: Vec<String> = control["ports"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let reached: Vec<&String> = ports.iter().filter(|p| transports.contains(p)).collect();
        if reached.is_empty() {
            continue;
        }
        for port in reached {
            reach
                .entry(port.clone())
                .or_insert_with(|| (address.to_owned(), control["base"].clone()));
        }
        if control["modulated"] == json!(true) {
            skipped.push(address.to_owned());
        } else {
            controls.push((address.to_owned(), ports));
        }
    }
    let unreached = transports
        .iter()
        .filter(|p| !reach.contains_key(*p))
        .cloned()
        .collect();
    TempoTargets {
        transports,
        controls,
        skipped,
        unreached,
        reach,
    }
}

/// The `bpm` parameter port of a `describe` instance.
pub(super) fn bpm_port(instance: &Value) -> Option<String> {
    let bpm = instance["parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["name"] == json!("bpm"))
        .and_then(|p| p["address"].as_str())
        .map(str::to_owned);
    bpm.or_else(|| Some(format!("{}.bpm", instance["address"].as_str()?)))
}

pub(super) fn commit(context: &Context, arguments: &Value) -> Outcome {
    let address = address(arguments);
    let describe = ask(context, json!({"type": "describe"}))?;
    let control = describe["controls"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|c| c["address"] == json!(address))
        .cloned();
    let value = match arguments.get("value") {
        Some(value) => value.clone(),
        None => control.as_ref().map_or(Value::Null, |c| c["base"].clone()),
    };
    if let Some(control) = &control {
        let ports: Vec<String> = control["ports"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        // As written and sent: clamped to the control's range (ADR 0042).
        let written = within(
            value
                .as_f64()
                .or_else(|| control["default"].as_f64())
                .unwrap_or(0.0),
            &Bounds::of(control),
        );
        // The file's own value is the baseline for what is written there
        // (`docs/agent-interface.md` "Safety").
        {
            let gains = current_gains(context)?;
            let file = control["inFile"]
                .as_bool()
                .filter(|in_file| *in_file)
                .and_then(|_| file_value(context, control));
            for port in ports.iter().filter(|p| gains.is_gain(p)) {
                let file = file.unwrap_or_else(|| control["default"].as_f64().unwrap_or(1.0));
                if !gain::commit_allowed(context.max_gain, written, file) {
                    return Err(refused(format!(
                        "refused: this would write {port} = {written} into project.toml, above --max-gain {} and above the file's {file}. Start `signal mcp` with a higher --max-gain to allow it.",
                        context.max_gain
                    )));
                }
            }
        }
        guard_live(
            context,
            &ports
                .into_iter()
                .map(|p| (p, Some(written)))
                .collect::<Vec<_>>(),
        )?;
    }
    let reply = bare(ask(
        context,
        json!({"type": "commit", "address": address, "value": value}),
    )?);
    let summary = format!(
        "committed {address} = {} to {}",
        reply["value"],
        reply["file"].as_str().unwrap_or("project.toml")
    );
    Ok((reply, summary))
}

/// A control's value in project.toml (the plan's base for its first port).
pub(super) fn file_value(context: &Context, control: &Value) -> Option<f64> {
    let project = Project::from_sources_in(sources(context).ok()?, &context.dir).ok()?;
    let plan = project.plan(context.registry).ok()?.plan;
    let port = control["ports"].get(0)?.as_str()?;
    let (instance, parameter) = port.rsplit_once('.')?;
    plan.instances
        .iter()
        .find(|i| i.address.to_string() == instance)?
        .parameters
        .get(parameter)
        .copied()
}

pub(super) fn revert(context: &Context, arguments: &Value) -> Outcome {
    let address = address(arguments);
    let ports = ports_of(context, &address)?;
    {
        let gains = current_gains(context)?;
        let project = Project::from_sources_in(sources(context)?, &context.dir).ok();
        let plan = project
            .and_then(|p| p.plan(context.registry).ok())
            .map(|p| p.plan);
        let file = |port: &str| -> Option<f64> {
            let (instance, parameter) = port.rsplit_once('.')?;
            plan.as_ref()?
                .instances
                .iter()
                .find(|i| i.address.to_string() == instance)?
                .parameters
                .get(parameter)
                .copied()
        };
        let reached: Vec<(String, Option<f64>)> = ports
            .iter()
            .map(|p| (p.clone(), file(p).filter(|_| gains.is_gain(p))))
            .collect();
        guard_live(context, &reached)?;
    }
    let reply = bare(ask(context, json!({"type": "revert", "address": address}))?);
    let summary = format!("reverted {address} to the file's {}", reply["value"]);
    Ok((reply, summary))
}
