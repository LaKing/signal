//! `signal mcp` (M2.12-1, ADR 0029, `docs/agent-interface.md`): the built
//! binary spoken to over stdio as an MCP client does, on copies of test
//! projects (the committed ones are never written), on the null driver (no
//! test plays audio). MCP conformance (both eras: `initialize` and the
//! current revision's per-request `_meta`), one test per tool, read-only
//! mode, the scripted session of AC11 on a copy of `projects/studio`, and
//! (`attach`, loopback: not runnable where no port can be bound) a server
//! attached to a running `signal ui`. The gain ceiling: `mcp_gain.rs`.

mod mcp_common;

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use mcp_common::{Mcp, copy_of, fixture};
use serde_json::{Value, json};

#[path = "mcp/edits.rs"]
mod edits;
#[path = "mcp/protocol.rs"]
mod protocol;
#[path = "mcp/slots.rs"]
mod slots;

const TOOLS: [&str; 46] = [
    "project_info",
    "graph",
    "modules",
    "describe_instance",
    "read_file",
    "snapshot_list",
    "stats",
    "set_parameter",
    "ramp_parameter",
    "trigger",
    "transport",
    "commit",
    "revert",
    "snapshot_save",
    "snapshot_restore",
    "snapshot_undo",
    "snapshot_exclude",
    "snapshot_transition",
    "snapshot_move",
    "snapshot_delete",
    "patch",
    "schematic_move",
    "vendor",
    "slot_add",
    "slot_load",
    "slot_unload",
    "slot_map",
    "slot_voices",
    "slot_interface",
    "slot_inside",
    "slot_ungroup",
    "slot_group",
    "slot_make",
    "write_pattern",
    "write_panel",
    "write_file",
    "meter",
    "scope",
    "read_stream",
    "render",
    "ui_check",
    "check",
    "library",
    "session_start",
    "session_stop",
    "replay",
];

fn names(list: &Value) -> Vec<String> {
    list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

/// The live base of a control, from `project_info`.
fn control_base(mcp: &mut Mcp, address: &str) -> f64 {
    let info = mcp.ok("project_info", json!({}));
    info["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["address"] == address)
        .unwrap_or_else(|| panic!("no control {address}: {info}"))["base"]
        .as_f64()
        .unwrap()
}

// ---------------------------------------------------------------------------
// One test per tool.

#[test]
fn project_info() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-project-info"), &[]);
    let info = mcp.ok("project_info", json!({}));
    assert_eq!(info["project"], "sine");
    assert_eq!(info["sampleRate"], 48000);
    assert_eq!(info["mode"], "in-process");
    assert_eq!(info["driver"], "null", "no --audio: the null driver");
    assert_eq!(info["maxGain"], 0.25);
    assert_eq!(info["playing"], true);
    assert_eq!(info["writerLock"], true, "APFS gives the lock: {info}");
    assert_eq!(info["files"][""].as_str().unwrap().len(), 64);
    let gain = &info["gain"][0];
    assert_eq!(gain["port"], "/out.gain");
    assert_eq!(gain["aboveCeiling"], true, "the file's 0.5: {info}");
    assert!(mcp.finish().success());
}

#[test]
fn graph() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-graph"), &[]);
    let graph = mcp.ok("graph", json!({}));
    assert_eq!(graph["top"]["instances"].as_array().unwrap().len(), 2);
    let top = mcp.ok("graph", json!({"level": ""}));
    assert_eq!(top["inside"]["connections"].as_array().unwrap().len(), 2);
    assert!(
        mcp.refused("graph", json!({"level": "nope"}))
            .contains("nope")
    );
    assert!(mcp.finish().success());
}

#[test]
fn modules() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-modules"), &[]);
    let found = mcp.ok("modules", json!({"query": "sine"}));
    let primitives = found["primitives"].as_array().unwrap();
    assert!(primitives.iter().any(|m| m["module"] == "std.sine_osc"));
    let filters = mcp.ok("modules", json!({"category": "filter"}));
    let filters = filters["primitives"].as_array().unwrap();
    assert!(!filters.is_empty() && filters.iter().all(|m| m["category"] == "filter"));
    let all = mcp.ok("modules", json!({}));
    assert!(
        all["composites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["module"] == "lib.tape_echo")
    );
    // A composite's `inside` is the Add module browser's (`modules` with
    // `inside: true`), not the catalogue's: neither the tool nor the
    // resource has it.
    assert!(
        all["composites"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m.get("inside").is_none())
    );
    let read = mcp.rpc("resources/read", json!({"uri": "signal://modules"}));
    let text = read["result"]["contents"][0]["text"].as_str().unwrap();
    let resource: serde_json::Value = serde_json::from_str(text).unwrap();
    let composites = resource["composites"].as_array().unwrap();
    assert!(composites.iter().any(|m| m["module"] == "lib.tape_echo"));
    assert!(composites.iter().all(|m| m.get("inside").is_none()));
    assert!(mcp.finish().success());
}

#[test]
fn describe_instance() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-describe"), &[]);
    let osc = mcp.ok("describe_instance", json!({"address": "osc"}));
    assert_eq!(osc["address"], "/osc");
    assert_eq!(osc["instances"][0]["module"], "std.sine_osc");
    assert_eq!(osc["controls"][0]["address"], "/osc.freq");
    assert!(
        mcp.refused("describe_instance", json!({"address": "/nope"}))
            .contains("/nope")
    );
    assert!(mcp.finish().success());
}

#[test]
fn read_file() {
    let dir = copy_of("studio", "tool-read-file");
    let mut mcp = Mcp::started(&dir, &[]);
    let project = mcp.ok("read_file", json!({"file": "project.toml"}));
    assert_eq!(project["text"], mcp.file("project.toml"));
    assert_eq!(project["base"].as_str().unwrap().len(), 64);
    let composite = mcp.ok("read_file", json!({"file": "composites/tape_delay.toml"}));
    assert_eq!(composite["text"], mcp.file("composites/tape_delay.toml"));
    let pattern = mcp.ok("read_file", json!({"file": "patterns/melody.toml"}));
    assert_eq!(pattern["kind"], "notes");
    let panel = mcp.ok("read_file", json!({"file": "ui/main.html"}));
    assert_eq!(panel["text"], mcp.file("ui/main.html"));
    assert!(panel["html"].is_string());
    let positions = mcp.ok("read_file", json!({"file": "ui/schematic.toml"}));
    assert_eq!(positions["exists"], false);
    assert!(
        mcp.refused("read_file", json!({"file": "../outside.toml"}))
            .contains("bad-value")
    );
    assert!(mcp.finish().success());
}

#[test]
fn stats() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-stats"), &[]);
    let stats = mcp.ok("stats", json!({}));
    assert!(stats["frame"].as_u64().is_some());
    assert_eq!(stats["clients"].as_array().unwrap().len(), 1);
    assert!(mcp.finish().success());
}

#[test]
fn meter() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-meter"), &[]);
    let levels = mcp.ok("meter", json!({"window_ms": 300}));
    let channels = levels["channels"].as_array().unwrap();
    assert_eq!(channels.len(), 2, "{levels}");
    let peak = channels[0]["peak"].as_f64().unwrap();
    // A sine at gain 0.5, held at the output ceiling (--max-gain 0.25).
    assert_eq!(peak, 0.25, "a sine at gain 0.5, held at 0.25: {levels}");
    let ports = mcp.ok("meter", json!({"ports": ["/osc.out"], "window_ms": 100}));
    assert!(ports["ports"][0]["peak"].as_f64().unwrap() > 0.9, "{ports}");
    let short = mcp.refused("meter", json!({"ports": ["/osc.out"], "window_ms": 10}));
    assert!(short.contains("at least"), "{short}");
    assert!(mcp.finish().success());
}

#[test]
fn scope() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-scope"), &[]);
    let scope = mcp.ok("scope", json!({"port": "/osc.out", "points": 64}));
    let points = scope["points"].as_array().unwrap();
    assert!(!points.is_empty() && points.len() <= 64, "{scope}");
    assert!(scope["peak"].as_f64().unwrap() > 0.9);
    assert!(
        mcp.refused("scope", json!({"port": "/nope.out"}))
            .contains("not-a-signal-output")
    );
    assert!(mcp.finish().success());
}

#[test]
fn read_stream() {
    let mut mcp = Mcp::started(&copy_of("studio", "tool-read-stream"), &[]);
    let read = mcp.ok("read_stream", json!({}));
    let streams = read["streams"].as_array().unwrap();
    let step = streams.iter().find(|s| s["port"] == "/drums.step").unwrap();
    let (min, max) = (step["min"].as_f64().unwrap(), step["max"].as_f64().unwrap());
    assert!((0.0..=255.0).contains(&min) && max <= 255.0, "{step}");
    assert!(
        max > min,
        "the step moves within a second at 120 bpm: {step}"
    );
    assert_eq!(step["step"].as_f64().unwrap().fract(), 0.0);
    let position = streams
        .iter()
        .find(|s| s["port"] == "/melody.position")
        .unwrap();
    assert!(
        position["last"].as_f64().unwrap() != position["first"].as_f64().unwrap(),
        "{position}"
    );
    assert_eq!(read["transport"][0]["bpm"], 120.0);
    assert!(mcp.finish().success());
}

#[test]
fn render() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-render"), &[]);
    let rendered = mcp.ok("render", json!({"seconds": 0.5}));
    assert_eq!(rendered["frames"], 24000);
    let wav = rendered["wav"].as_str().unwrap();
    let out = mcp.out.canonicalize().unwrap();
    assert!(
        Path::new(wav).starts_with(&out),
        "under --out ({}): {wav}",
        out.display()
    );
    assert_eq!(rendered["played"], false);
    assert!(fs::metadata(wav).unwrap().len() > 24000 * 8);
    assert_eq!(
        rendered["hashes"]["audio_fnv1a64"].as_str().unwrap().len(),
        16
    );
    assert!(rendered["metrics"].is_object());
    assert!(mcp.finish().success());
}

#[test]
fn ui_check() {
    let mut mcp = Mcp::started(&copy_of("studio", "tool-ui-check"), &[]);
    let checked = mcp.ok("ui_check", json!({}));
    assert_eq!(checked["ok"], true, "{checked}");
    assert_eq!(checked["panels"][0]["file"], "ui/main.html");
    assert!(mcp.finish().success());
}

#[test]
fn check() {
    let dir = fixture("sine", "tool-check");
    let mut mcp = Mcp::started(&dir, &[]);
    assert_eq!(mcp.ok("check", json!({}))["ok"], true);
    assert!(mcp.finish().success());
    fs::write(
        dir.join("project.toml"),
        fs::read_to_string(dir.join("project.toml"))
            .unwrap()
            .replace("std.sine_osc", "std.no_such"),
    )
    .unwrap();
    // A project that does not load: the server does not start.
    let output = Command::new(env!("CARGO_BIN_EXE_signal"))
        .arg("mcp")
        .arg(&dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "nothing on stdout");
}

#[test]
fn library() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-library"), &[]);
    let library = mcp.ok("library", json!({}));
    let composites = library["composites"].as_array().unwrap();
    assert!(composites.iter().any(|c| c["module"] == "lib.tape_echo"));
    assert!(library["changelog"].as_str().unwrap().contains('#'));
    assert!(library["version"].is_string());
    assert!(mcp.finish().success());
}

/// The session tools: `session_start`, `session_stop`, `replay` (AC13).
#[test]
fn session_start_stop_and_replay() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-session"), &[]);
    mcp.ok(
        "set_parameter",
        json!({"address": "/osc.freq", "value": 330}),
    );
    let unsaved = mcp.refused("session_start", json!({}));
    assert!(unsaved.contains("unsaved"), "{unsaved}");
    assert!(
        mcp.refused("session_stop", json!({}))
            .contains("session_start")
    );
    assert_eq!(
        mcp.ok("session_start", json!({"discard": true}))["recording"],
        true
    );
    mcp.ok(
        "set_parameter",
        json!({"address": "/osc.freq", "value": 220}),
    );
    thread::sleep(Duration::from_millis(300));
    let stopped = mcp.ok("session_stop", json!({}));
    let session = stopped["session"].as_str().unwrap();
    assert!(fs::metadata(format!("{session}/session.toml")).is_ok());
    assert!(fs::metadata(stopped["wav"].as_str().unwrap()).is_ok());
    let replayed = mcp.ok("replay", json!({}));
    assert_eq!(replayed["identical"], true, "{replayed}");
    assert_eq!(replayed["capturedFnv1a64"], stopped["capturedFnv1a64"]);
    // The sine plays at gain 0.5: the capture is the device's output, held
    // at the 0.25 ceiling, so it equals the replay held the same way, not
    // the replay's own audio.
    assert_eq!(stopped["ceiling"], 0.25);
    assert_eq!(replayed["ceiling"], 0.25);
    assert_eq!(replayed["heldFnv1a64"], stopped["capturedFnv1a64"]);
    assert_ne!(replayed["audio_fnv1a64"], replayed["heldFnv1a64"]);
    assert_eq!(
        mcp.ok("project_info", json!({}))["playing"],
        true,
        "plays on"
    );
    assert!(mcp.finish().success());
}

// ---------------------------------------------------------------------------
// AC11: a scripted agent session on a copy of projects/studio.

#[test]
fn a_scripted_session_on_studio_lands_in_text_and_replays_bit_identically() {
    let dir = copy_of("studio", "ac11-studio");
    let mut mcp = Mcp::started(&dir, &[]);
    mcp.ok("session_start", json!({}));

    // A knob: the mixer's first level, set live, then committed into the text.
    mcp.ok(
        "set_parameter",
        json!({"address": "/bus.a_level", "value": -8}),
    );
    mcp.ok("commit", json!({"address": "/bus.a_level"}));
    assert!(
        mcp.file("project.toml").contains("a_level = -8"),
        "{}",
        mcp.file("project.toml")
    );

    // A pattern: the melody's first note an octave up.
    let melody = mcp.ok("read_file", json!({"file": "patterns/melody.toml"}));
    let text = melody["text"].as_str().unwrap();
    let edited = text.replacen("{ key = 33, start = 0,", "{ key = 45, start = 0,", 1);
    assert_ne!(edited, text);
    mcp.ok(
        "write_pattern",
        json!({"name": "melody", "text": edited, "base": melody["base"]}),
    );
    assert_eq!(mcp.file("patterns/melody.toml"), edited);

    // A module and a wire: a low-pass after the DC blocker, into the bus.
    let graph = mcp.ok("graph", json!({}));
    let base = graph["files"][""].clone();
    mcp.ok(
        "patch",
        json!({"base": base, "ops": [
            {"op": "instance.add", "name": "air", "module": "std.onepole", "params": {"cutoff_hz": 8000}},
            {"op": "connection.add", "from": "dc.out", "to": "air.in"},
        ]}),
    );
    let text = mcp.file("project.toml");
    assert!(
        text.contains("air = { module = \"std.onepole\", cutoff_hz = 8000 }"),
        "{text}"
    );
    assert!(
        text.contains("{ from = \"dc.out\", to = \"air.in\" }"),
        "{text}"
    );
    // The reload swaps it in.
    let until = Instant::now() + Duration::from_secs(20);
    while mcp
        .call("describe_instance", json!({"address": "/air"}))
        .get("isError")
        == Some(&json!(true))
    {
        assert!(Instant::now() < until, "the patch was not applied live");
        thread::sleep(Duration::from_millis(50));
    }

    // A meter: the output plays.
    let levels = mcp.ok("meter", json!({"window_ms": 500}));
    assert!(
        levels["channels"][0]["peak"].as_f64().unwrap() > 0.0,
        "{levels}"
    );
    assert!(levels["channels"][0]["peak"].as_f64().unwrap() <= 0.25 + 1e-6);

    // A render of the text as it is now.
    let rendered = mcp.ok("render", json!({"seconds": 1}));
    assert_eq!(rendered["frames"], 48000);

    // The session: written, and its replay is the run, bit for bit.
    let stopped = mcp.ok("session_stop", json!({}));
    let replayed = mcp.ok("replay", json!({}));
    assert_eq!(replayed["identical"], true, "{replayed}");
    assert_eq!(replayed["audio_fnv1a64"], stopped["capturedFnv1a64"]);
    let session = stopped["session"].as_str().unwrap();
    let edits = fs::read_to_string(format!("{session}/edits.jsonl")).unwrap();
    assert!(!edits.is_empty(), "the session recorded the edits");
    assert!(
        fs::read_dir(format!("{session}/projects")).unwrap().count() > 1,
        "the patch and the pattern were swapped in as new versions"
    );
    assert!(mcp.finish().success());

    // Every change is in the text: what the files hold now.
    let text = fs::read_to_string(dir.join("project.toml")).unwrap();
    assert!(text.contains("a_level = -8") && text.contains("air = {"));
    assert_eq!(
        fs::read_to_string(dir.join("patterns/melody.toml")).unwrap(),
        edited
    );
}
