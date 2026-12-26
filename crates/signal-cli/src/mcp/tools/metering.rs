//! The tools that measure what plays.

use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::control::{TEMPO_MODULES, bpm_port, tempo_targets};
use super::guards::unsubscribe;
use super::{Outcome, Refused, ask, lock, refused, text_arg};
use crate::mcp::Context;
use crate::mcp::client::Frame;

// ---------------------------------------------------------------------------
// Observe.

/// The window in milliseconds, at least one 256-point block at `rate`.
fn window(arguments: &Value, default: f64, rate: f64) -> Result<Duration, Refused> {
    let window = arguments
        .get("window_ms")
        .and_then(Value::as_f64)
        .unwrap_or(default);
    let minimum = 256.0 / rate * 1000.0;
    if window < minimum {
        return Err(refused(format!(
            "window_ms must be at least {} at {rate} points per second: a scope stream delivers blocks of 256 points",
            minimum.ceil()
        )));
    }
    Ok(Duration::from_secs_f64(window / 1000.0))
}

/// Subscribes to `stream`, collects its frames over `window` (and until at
/// least one arrived, within a bound), then unsubscribes.
pub(super) fn collect(
    context: &Context,
    stream: Value,
    window: Duration,
    block: Duration,
) -> Result<(Value, Vec<Frame>), Refused> {
    let mut message = stream.clone();
    message["type"] = json!("subscribe");
    let reply = ask(context, message)?;
    let sub = reply["sub"].as_u64().unwrap_or(0) as u32;
    let start = Instant::now();
    // A loaded machine delivers late: wait for a first frame well past the
    // window before saying nothing arrived.
    let until = start + window + block + Duration::from_secs(5);
    let mut frames = Vec::new();
    loop {
        thread::sleep(Duration::from_millis(5));
        frames.extend(lock(context).client.frames(sub));
        let now = Instant::now();
        if (now >= start + window && !frames.is_empty()) || now >= until {
            break;
        }
    }
    unsubscribe(context, sub);
    if frames.is_empty() {
        let what = stream["port"]
            .as_str()
            .or(stream["source"].as_str())
            .unwrap_or("the stream");
        return Err(refused(format!(
            "no data arrived from {what} within {:.1} s (is the project playing? `project_info` says)",
            (until - start).as_secs_f64()
        )));
    }
    Ok((reply, frames))
}

fn db(level: f64) -> Value {
    if level > 0.0 {
        json!(20.0 * level.log10())
    } else {
        Value::Null
    }
}

fn levels(points: &[f32]) -> (f64, f64) {
    let peak = points.iter().fold(0.0f64, |p, x| p.max(f64::from(x.abs())));
    let rms = if points.is_empty() {
        0.0
    } else {
        (points.iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() / points.len() as f64).sqrt()
    };
    (peak, rms)
}

pub(super) fn meter(context: &Context, arguments: &Value) -> Outcome {
    if let Some(ports) = arguments.get("ports").and_then(Value::as_array) {
        let rate = 4800.0;
        let span = window(arguments, 500.0, rate)?;
        let mut levels_of = Vec::new();
        for port in ports.iter().filter_map(Value::as_str) {
            let (_, frames) = collect(
                context,
                json!({"stream": "scope", "port": port, "rate": rate}),
                span,
                Duration::from_secs_f64(256.0 / rate),
            )?;
            let points: Vec<f32> = frames.iter().flat_map(Frame::f32s).collect();
            let (peak, rms) = levels(&points);
            levels_of.push(json!({"port": port, "peak": peak, "rms": rms, "peakDb": db(peak), "rmsDb": db(rms), "points": points.len()}));
        }
        let summary = levels_of
            .iter()
            .map(|l| {
                format!(
                    "{} peak {:.4} rms {:.4}",
                    l["port"].as_str().unwrap_or(""),
                    l["peak"].as_f64().unwrap_or(0.0),
                    l["rms"].as_f64().unwrap_or(0.0)
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Ok((json!({"ports": levels_of, "decimated": true}), summary));
    }
    let source = arguments
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("output");
    let span = window(arguments, 500.0, f64::INFINITY)?;
    let (_, frames) = collect(
        context,
        json!({"stream": "meters", "source": source, "rate": 30}),
        span,
        Duration::from_millis(100),
    )?;
    // Per channel: the highest peak, and the RMS over every frame covered.
    let mut channels: Vec<(f64, f64, f64)> = Vec::new();
    for frame in &frames {
        let covered = f64::from(frame.extra.max(1));
        for (c, pair) in frame.f32s().chunks(2).enumerate() {
            if channels.len() <= c {
                channels.push((0.0, 0.0, 0.0));
            }
            if let (Some(channel), [peak, rms]) = (channels.get_mut(c), pair) {
                channel.0 = channel.0.max(f64::from(*peak));
                channel.1 += f64::from(*rms).powi(2) * covered;
                channel.2 += covered;
            }
        }
    }
    let channels: Vec<Value> = channels
        .iter()
        .enumerate()
        .map(|(c, (peak, sum, covered))| {
            let rms = if *covered > 0.0 {
                (sum / covered).sqrt()
            } else {
                0.0
            };
            json!({"channel": c, "peak": peak, "rms": rms, "peakDb": db(*peak), "rmsDb": db(rms)})
        })
        .collect();
    let summary = if channels.is_empty() {
        format!("no {source} levels arrived (is it playing?)")
    } else {
        channels
            .iter()
            .map(|c| {
                format!(
                    "ch {} peak {:.4} rms {:.4}",
                    c["channel"],
                    c["peak"].as_f64().unwrap_or(0.0),
                    c["rms"].as_f64().unwrap_or(0.0)
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    Ok((
        json!({"source": source, "frames": frames.len(), "channels": channels}),
        summary,
    ))
}

pub(super) fn scope(context: &Context, arguments: &Value) -> Outcome {
    let port = text_arg(arguments, "port");
    let rate = arguments
        .get("rate")
        .and_then(Value::as_f64)
        .unwrap_or(4800.0);
    let span = window(arguments, 200.0, rate)?;
    let wanted = arguments
        .get("points")
        .and_then(Value::as_u64)
        .unwrap_or(256) as usize;
    let (reply, frames) = collect(
        context,
        json!({"stream": "scope", "port": port, "rate": rate}),
        span,
        Duration::from_secs_f64(256.0 / rate),
    )?;
    let first = frames.first().map(|f| f.first);
    let points: Vec<f32> = frames.iter().flat_map(Frame::f32s).collect();
    let (peak, rms) = levels(&points);
    let step = points.len().div_ceil(wanted.max(1)).max(1);
    let shown: Vec<f32> = points.iter().step_by(step).copied().collect();
    let summary = format!(
        "{port}: {} points ({} shown), peak {peak:.4}, rms {rms:.4}",
        points.len(),
        shown.len()
    );
    Ok((
        json!({
            "port": port,
            "decimation": reply["decimation"],
            "firstFrame": first,
            "every": step,
            "points": shown,
            "peak": peak,
            "rms": rms,
        }),
        summary,
    ))
}

pub(super) fn read_stream(context: &Context, arguments: &Value) -> Outcome {
    let rate = arguments
        .get("rate")
        .and_then(Value::as_f64)
        .unwrap_or(512.0);
    let span = window(arguments, 1000.0, rate)?;
    let describe = ask(context, json!({"type": "describe"}))?;
    let instances = describe["instances"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let ports: Vec<String> = match arguments.get("ports").and_then(Value::as_array) {
        Some(ports) => ports
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        None => instances
            .iter()
            .filter_map(|i| {
                let output = match i["module"].as_str()? {
                    "std.step_seq8" => "step",
                    "std.note_seq" => "position",
                    _ => return None,
                };
                Some(format!("{}.{output}", i["address"].as_str()?))
            })
            .collect(),
    };
    if ports.is_empty() {
        return Err(refused(
            "the project has no sequencer (std.step_seq8, std.note_seq): name `ports` to read",
        ));
    }
    let mut read = Vec::new();
    for port in &ports {
        let (_, frames) = collect(
            context,
            json!({"stream": "scope", "port": port, "rate": rate}),
            span,
            Duration::from_secs_f64(256.0 / rate),
        )?;
        let points: Vec<f32> = frames.iter().flat_map(Frame::f32s).collect();
        if points.is_empty() {
            return Err(refused(format!("no data arrived from {port}")));
        }
        let last_frame = frames
            .last()
            .map(|f| f.first + u64::from(f.count.saturating_sub(1)) * u64::from(f.extra.max(1)));
        let min = points.iter().copied().fold(f32::INFINITY, f32::min);
        let max = points.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mut entry = json!({
            "port": port,
            "points": points.len(),
            "first": points.first(),
            "last": points.last(),
            "min": points.first().map(|_| min),
            "max": points.first().map(|_| max),
            "lastFrame": last_frame,
        });
        if port.ends_with(".step") {
            entry["step"] = json!(points.last().map(|s| s.round() as i64));
        }
        if port.ends_with(".position") {
            entry["position"] = json!(points.last());
        }
        read.push(entry);
    }
    // Each transport's bpm: the live base of the control `tempo` sets
    // (`control`; null when no top-level control reaches it), else the
    // plan's base (`planBpm`: the files' value, which a live change does not
    // move until it is committed). A control a connection drives
    // (`modulated`) is not one `tempo` sets: it is named as `wired`, with
    // `control` and `bpm` null, since what plays is what the connection
    // makes of it.
    let targets = tempo_targets(&describe);
    let reach = targets.reach;
    let wired = targets.skipped;
    let bpm: Vec<Value> = instances
        .iter()
        .filter(|i| TEMPO_MODULES.iter().any(|m| i["module"] == json!(m)))
        .map(|i| {
            let plan = i["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| p["name"] == json!("bpm"))
                .map_or(Value::Null, |p| p["base"].clone());
            let control = bpm_port(i).and_then(|p| reach.get(&p).cloned());
            if let Some((address, _)) = control.as_ref().filter(|c| wired.contains(&c.0)) {
                return json!({
                    "instance": i["address"],
                    "control": null,
                    "wired": address,
                    "bpm": null,
                    "planBpm": plan,
                });
            }
            json!({
                "instance": i["address"],
                "control": control.as_ref().map(|c| c.0.clone()),
                "wired": null,
                "bpm": control.map_or_else(|| plan.clone(), |c| c.1),
                "planBpm": plan,
            })
        })
        .collect();
    let pong = ask(context, json!({"type": "ping"}))?;
    let summary = read
        .iter()
        .map(|r| format!("{} = {}", r["port"].as_str().unwrap_or(""), r["last"]))
        .collect::<Vec<_>>()
        .join("; ");
    Ok((
        json!({"frame": pong["frame"], "streams": read, "transport": bpm}),
        summary,
    ))
}
