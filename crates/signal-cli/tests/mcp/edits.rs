//! The tools that play and edit.

use std::fs;

use serde_json::{Value, json};

use super::mcp_common::{Mcp, copy_of, fixture, stale};
use super::{control_base, mcp_common};

#[test]
fn set_parameter() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-set"), &[]);
    let ack = mcp.ok(
        "set_parameter",
        json!({"address": "/osc.freq", "value": 330}),
    );
    assert_eq!(ack["outcome"], "scheduled");
    assert!(ack["frame"].as_u64().is_some());
    assert_eq!(control_base(&mut mcp, "/osc.freq"), 330.0);
    assert!(
        mcp.file("project.toml").contains("freq = 440"),
        "not committed"
    );
    let unknown = mcp.refused("set_parameter", json!({"address": "/nope.x", "value": 1}));
    assert!(unknown.contains("unknown-address"), "{unknown}");
    assert!(mcp.finish().success());
}

/// ADR 0042: a composite export's own range is the control's in MCP, and
/// a value outside it is clamped (the studio's kick909 `attack`: [0, 2]).
#[test]
fn an_export_s_own_range() {
    let mut mcp = Mcp::started(&copy_of("studio", "tool-export-range"), &[]);
    let kick = mcp.ok("describe_instance", json!({"address": "kick"}));
    let attack = kick["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["address"] == "/kick.attack")
        .unwrap_or_else(|| panic!("{kick}"))
        .clone();
    assert_eq!(
        (attack["min"].clone(), attack["max"].clone()),
        (json!(0.0), json!(2.0))
    );
    mcp.ok(
        "set_parameter",
        json!({"address": "/kick.attack", "value": -1000000}),
    );
    assert_eq!(control_base(&mut mcp, "/kick.attack"), 0.0, "clamped");
    // ADR 0043: a discrete export's value set, named, and the nearest taken.
    let synth = mcp.ok("describe_instance", json!({"address": "synth"}));
    let wave = synth["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["address"] == "/synth.osc1_wave")
        .unwrap_or_else(|| panic!("{synth}"))
        .clone();
    assert_eq!(
        wave["values"][3],
        json!({"value": 3.0, "label": "triangle"}),
        "{wave}"
    );
    mcp.ok(
        "set_parameter",
        json!({"address": "/synth.osc1_wave", "value": 2.3}),
    );
    assert_eq!(
        control_base(&mut mcp, "/synth.osc1_wave"),
        2.0,
        "the nearest value"
    );
    assert!(mcp.finish().success());
}

#[test]
fn ramp_parameter() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-ramp"), &[]);
    let ack = mcp.ok(
        "ramp_parameter",
        json!({"address": "/osc.freq", "to": 220, "ms": 5}),
    );
    assert_eq!(ack["outcome"], "scheduled");
    assert_eq!(control_base(&mut mcp, "/osc.freq"), 220.0);
    assert!(mcp.finish().success());
}

#[test]
fn trigger() {
    let mut mcp = Mcp::started(&copy_of("studio", "tool-trigger"), &[]);
    let ack = mcp.ok("trigger", json!({"address": "/melody.reset"}));
    assert_eq!(ack["outcome"], "scheduled", "{ack}");
    assert!(mcp.finish().success());
}

#[test]
fn transport() {
    let mut mcp = Mcp::started(&copy_of("studio", "tool-transport"), &[]);
    let stopped = mcp.ok("transport", json!({"action": "stop"}));
    assert_eq!(stopped["playing"], false);
    assert_eq!(mcp.ok("project_info", json!({}))["playing"], false);
    let started = mcp.ok("transport", json!({"action": "start"}));
    assert_eq!(started["playing"], true);
    let tempo = mcp.ok("transport", json!({"action": "tempo", "bpm": 100}));
    assert_eq!(tempo["addresses"], json!(["/transport.bpm"]));
    assert_eq!(control_base(&mut mcp, "/transport.bpm"), 100.0);
    assert!(mcp.finish().success());
    let mut sine = Mcp::started(&fixture("sine", "tool-transport-none"), &[]);
    let none = sine.refused("transport", json!({"action": "tempo", "bpm": 100}));
    assert!(none.contains("no std.transport"), "{none}");
    assert!(none.contains("no std.playhead"), "{none}");
    assert!(sine.finish().success());
}

/// The tempo of `lib.transport` (a std.playhead, ADR 0033): studio-transport's
/// `/transport.bpm`, set live as `set_parameter` sets a control (the file
/// unchanged until a commit), and ramped; `read_stream` shows the live value
/// and the control next to the plan's.
#[test]
fn transport_tempo_on_a_playhead() {
    let mut mcp = Mcp::started(&fixture("studio-transport", "tool-tempo-playhead"), &[]);
    let file = mcp.file("project.toml");
    let tempo = mcp.ok("transport", json!({"action": "tempo", "bpm": 140}));
    assert_eq!(tempo["addresses"], json!(["/transport.bpm"]), "{tempo}");
    assert_eq!(tempo["skipped"], json!([]), "{tempo}");
    assert_eq!(tempo["unreached"], json!([]), "{tempo}");
    assert_eq!(tempo["late"], json!([]), "{tempo}");
    assert_eq!(tempo["acks"][0]["outcome"], "scheduled", "{tempo}");
    assert_eq!(tempo["acks"][0]["requested"], tempo["at"], "{tempo}");
    assert_eq!(control_base(&mut mcp, "/transport.bpm"), 140.0);
    assert_eq!(mcp.file("project.toml"), file, "a live set, not committed");
    let streams = mcp.ok("read_stream", json!({}));
    assert_eq!(
        streams["transport"],
        json!([{"instance": "/transport/playhead", "control": "/transport.bpm", "wired": null, "bpm": 140.0, "planBpm": 120.0}]),
        "{streams}"
    );
    let ramp = mcp.ok("transport", json!({"action": "tempo", "bpm": 90, "ms": 5}));
    assert_eq!(ramp["acks"][0]["outcome"], "scheduled", "{ramp}");
    assert_eq!(control_base(&mut mcp, "/transport.bpm"), 90.0);
    mcp.ok("commit", json!({"address": "/transport.bpm"}));
    assert!(
        mcp.file("project.toml").contains("bpm = 90"),
        "{}",
        mcp.file("project.toml")
    );
    assert!(mcp.finish().success());
}

/// Several transports: every top-level control reaching an unwired bpm is
/// set on one frame (all acks the same requested and effective frame, none
/// late); one a connection drives is skipped, one no top-level control
/// reaches is listed as unreached; with nothing left: refused, naming both.
#[test]
fn transport_tempo_on_several_playheads() {
    let text = |c_bpm: &str| {
        format!(
            "schema_version = 1\n\
             [project]\nname = \"tempi\"\nsample_rate = 48000\nseed = 1\n\
             [instances]\n\
             a = {{ module = \"lib.transport\" }}\n\
             b = {{ module = \"std.playhead\", bpm = 100 }}\n\
             c = {{ module = \"lib.transport\" }}\n\
             h = {{ module = \"hidden\" }}\n\
             k = {{ module = \"std.const\", value = 128 }}\n\
             osc = {{ module = \"std.sine_osc\", freq = 440 }}\n\
             out = {{ module = \"std.audio_out\", gain = 0.5 }}\n\
             [wiring]\nconnections = [\n\
             {c_bpm}\
             {{ from = \"osc.out\", to = \"out.l\" }},\n\
             {{ from = \"osc.out\", to = \"out.r\" }},\n]\n"
        )
    };
    // A playhead inside a composite that exports no bpm.
    let hidden = "schema_version = 1\n\
                  [composite]\nname = \"hidden\"\n\
                  [instances]\nplayhead = { module = \"std.playhead\" }\n\
                  [exports]\noutputs = { position = \"playhead.position\" }\n";
    let with_hidden = |text: &str, name: &str| {
        let dir = mcp_common::project(text, name);
        fs::create_dir_all(dir.join("composites")).unwrap();
        fs::write(dir.join("composites/hidden.toml"), hidden).unwrap();
        dir
    };
    let mut mcp = Mcp::started(
        &with_hidden(
            &text("{ from = \"k.out\", to = \"c.bpm\" },\n"),
            "tool-tempo-several",
        ),
        &[],
    );
    let tempo = mcp.ok("transport", json!({"action": "tempo", "bpm": 132}));
    assert_eq!(tempo["addresses"], json!(["/a.bpm", "/b.bpm"]), "{tempo}");
    assert_eq!(tempo["skipped"], json!(["/c.bpm"]), "{tempo}");
    assert_eq!(tempo["unreached"], json!(["/h/playhead.bpm"]), "{tempo}");
    assert_eq!(tempo["late"], json!([]), "{tempo}");
    let acks = tempo["acks"].as_array().unwrap();
    assert_eq!(acks.len(), 2, "{tempo}");
    for ack in acks {
        assert_eq!(ack["requested"], tempo["at"], "one stamp: {tempo}");
        assert_eq!(ack["frame"], tempo["at"], "applied on that frame: {tempo}");
        assert_eq!(ack["late"], false, "{tempo}");
    }
    assert_eq!(control_base(&mut mcp, "/a.bpm"), 132.0);
    assert_eq!(control_base(&mut mcp, "/b.bpm"), 132.0);
    // `read_stream` names the wired control as `wired`, never as the
    // control `tempo` sets, and claims no bpm for what plays there.
    let read = mcp.ok(
        "read_stream",
        json!({"ports": ["/osc.out"], "window_ms": 500}),
    );
    let entries = read["transport"].as_array().unwrap();
    let wired = entries
        .iter()
        .find(|e| e["wired"] == "/c.bpm")
        .unwrap_or_else(|| panic!("{read}"));
    assert_eq!(wired["control"], Value::Null, "{wired}");
    assert_eq!(wired["bpm"], Value::Null, "{wired}");
    let set = entries
        .iter()
        .find(|e| e["control"] == "/b.bpm")
        .unwrap_or_else(|| panic!("{read}"));
    assert_eq!(set["bpm"], 132.0, "{set}");
    assert_eq!(set["wired"], Value::Null, "{set}");
    // A ramp: the same, its start on one frame.
    let ramp = mcp.ok("transport", json!({"action": "tempo", "bpm": 90, "ms": 50}));
    for ack in ramp["acks"].as_array().unwrap() {
        assert_eq!(ack["requested"], ramp["at"], "{ramp}");
        assert_eq!(ack["late"], false, "{ramp}");
    }
    assert_eq!(ramp["acks"][0]["frame"], ramp["acks"][1]["frame"], "{ramp}");
    assert!(mcp.finish().success());

    let wired = "{ from = \"k.out\", to = \"a.bpm\" },\n\
                 { from = \"k.out\", to = \"b.bpm\" },\n\
                 { from = \"k.out\", to = \"c.bpm\" },\n";
    let mut mcp = Mcp::started(&with_hidden(&text(wired), "tool-tempo-wired"), &[]);
    let refused = mcp.refused("transport", json!({"action": "tempo", "bpm": 132}));
    assert!(
        refused.contains("a connection drives /a.bpm, /b.bpm, /c.bpm"),
        "{refused}"
    );
    assert!(
        refused.contains("no top-level control reaches /h/playhead.bpm"),
        "{refused}"
    );
    assert!(mcp.finish().success());
}

/// A project with includes (ADR 0035: projects/two-studios, with the studio
/// beside it as `../studio`): the gain guard loads it from its folder, so a
/// live edit and `check` work there. Neither include exports its `bpm`
/// (they declare no `[exports]`), so no top-level control reaches either
/// transport: the tempo is refused, naming both.
#[test]
fn live_edits_and_tempo_in_a_project_with_includes() {
    let base = mcp_common::scratch("tool-includes");
    let dir = base.join("two-studios");
    mcp_common::copy_dir(&mcp_common::root().join("projects/two-studios"), &dir);
    mcp_common::copy_dir(
        &mcp_common::root().join("projects/studio"),
        &base.join("studio"),
    );
    let mut mcp = Mcp::started(&dir, &[]);
    let set = mcp.ok(
        "set_parameter",
        json!({"address": "/mix_l.gain_a", "value": 0.4}),
    );
    assert_eq!(set["outcome"], "scheduled", "{set}");
    assert_eq!(control_base(&mut mcp, "/mix_l.gain_a"), 0.4);
    // ADR 0035 §10: an include's top-level parameters are controls (its
    // `set` overrides), so the tempo reaches both included transports.
    let tempo = mcp.ok("transport", json!({"action": "tempo", "bpm": 126}));
    assert_eq!(
        tempo["addresses"],
        json!(["/studio/transport.bpm", "/studio_transport/transport.bpm"]),
        "{tempo}"
    );
    let checked = mcp.ok("check", json!({}));
    assert_eq!(checked["ok"], true, "{checked}");
    // The host's edit paths load the edited files from the folder too
    // (review of ADR 0040): a patch and a file write are written, not
    // refused `does-not-load` for the includes.
    let patched = mcp.ok(
        "patch",
        json!({"ops": [{"op": "instance.add", "name": "spare", "module": "std.sine_osc", "params": {"freq": 220}}]}),
    );
    assert_eq!(patched["file"], "project.toml", "{patched}");
    assert!(
        mcp.file("project.toml")
            .contains("spare = { module = \"std.sine_osc\", freq = 220 }"),
        "{}",
        mcp.file("project.toml")
    );
    let read = mcp.ok("read_file", json!({"file": "project.toml"}));
    let text = read["text"].as_str().unwrap();
    let mix = "mix_l = { module = \"std.mix\", gain_a = 0.5, gain_b = 0.5 }";
    assert!(text.contains(mix), "{text}");
    let edited = text.replace(mix, &mix.replace("gain_a = 0.5", "gain_a = 0.25"));
    let written = mcp.ok(
        "write_file",
        json!({"file": "project.toml", "text": edited, "base": read["base"]}),
    );
    assert_eq!(written["file"], "project.toml", "{written}");
    assert_eq!(mcp.file("project.toml"), edited);
    assert!(mcp.finish().success());
}

#[test]
fn commit() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-commit"), &[]);
    mcp.ok(
        "set_parameter",
        json!({"address": "/osc.freq", "value": 330}),
    );
    let committed = mcp.ok("commit", json!({"address": "/osc.freq"}));
    assert_eq!(committed["value"], 330.0);
    assert!(
        mcp.file("project.toml").contains("freq = 330"),
        "{}",
        mcp.file("project.toml")
    );
    mcp.ok("commit", json!({"address": "/osc.freq", "value": 220}));
    assert!(mcp.file("project.toml").contains("freq = 220"));
    assert!(mcp.finish().success());
}

/// ADR 0041: a snapshot saved, the project changed, the snapshot restored
/// into project.toml (and live), overwritten only when asked, deleted.
#[test]
fn snapshots() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-snapshots"), &[]);
    assert_eq!(mcp.ok("snapshot_list", json!({}))["snapshots"], json!([]));
    let saved = mcp.ok("snapshot_save", json!({"name": " Első rész "}));
    assert_eq!(saved["name"], "Első rész");
    assert_eq!(saved["replaced"], false);
    assert_eq!(saved["count"], 2, "{saved}");
    let list = mcp.ok("snapshot_list", json!({}));
    assert_eq!(list["snapshots"][0]["values"]["/osc.freq"], 440.0, "{list}");
    assert_eq!(list["snapshots"][0]["values"]["/out.gain"], 0.5, "{list}");
    assert!(
        mcp.file("snapshots.toml")
            .contains("[snapshots.\"Első rész\"]")
    );

    mcp.ok("commit", json!({"address": "/osc.freq", "value": 330}));
    assert!(
        mcp.refused("snapshot_save", json!({"name": "Első rész"}))
            .contains("exists")
    );
    let restored = mcp.ok("snapshot_restore", json!({"name": "Első rész"}));
    assert_eq!(restored["written"], json!(["/osc.freq"]), "{restored}");
    assert_eq!(restored["skipped"], json!([]));
    assert!(mcp.file("project.toml").contains("freq = 440"));
    assert_eq!(control_base(&mut mcp, "/osc.freq"), 440.0);

    // The undo snapshot: what the restore replaced comes back, then again.
    let list = mcp.ok("snapshot_list", json!({}));
    assert_eq!(list["undo"], true, "{list}");
    mcp.ok("snapshot_undo", json!({}));
    assert_eq!(control_base(&mut mcp, "/osc.freq"), 330.0);
    mcp.ok("snapshot_undo", json!({}));
    assert_eq!(control_base(&mut mcp, "/osc.freq"), 440.0, "redone");
    // Left out of snapshots: a restore leaves it alone.
    let excluded = mcp.ok(
        "snapshot_exclude",
        json!({"address": "/osc.freq", "exclude": true}),
    );
    assert_eq!(excluded["inSnapshots"], false);
    assert!(
        mcp.file("project.toml")
            .contains("snapshot_exclude = [\"freq\"]")
    );
    mcp.ok("commit", json!({"address": "/osc.freq", "value": 300}));
    let kept = mcp.ok("snapshot_restore", json!({"name": "Első rész"}));
    assert_eq!(kept["skipped"][0]["reason"], "excluded", "{kept}");
    assert_eq!(control_base(&mut mcp, "/osc.freq"), 300.0);
    mcp.ok(
        "snapshot_exclude",
        json!({"address": "/osc.freq", "exclude": false}),
    );

    mcp.ok("commit", json!({"address": "/osc.freq", "value": 220}));
    let replaced = mcp.ok(
        "snapshot_save",
        json!({"name": "Első rész", "overwrite": true}),
    );
    assert_eq!(replaced["replaced"], true);
    assert!(mcp.file("snapshots.toml").contains("\"/osc.freq\" = 220"));
    assert!(
        mcp.refused("snapshot_restore", json!({"name": "nincs"}))
            .contains("unknown-snapshot")
    );
    // The transition time (ADR 0041 §10), and its override for one restore.
    let set = mcp.ok("snapshot_transition", json!({"ms": 1500}));
    assert_eq!(set["ms"], 1500);
    assert!(mcp.file("snapshots.toml").contains("transition_ms = 1500"));
    assert_eq!(mcp.ok("snapshot_list", json!({}))["transitionMs"], 1500);
    let once = mcp.ok(
        "snapshot_restore",
        json!({"name": "Első rész", "transitionMs": 0}),
    );
    assert_eq!(once["transitionMs"], 0, "{once}");
    assert!(
        mcp.refused("snapshot_transition", json!({"ms": 60001}))
            .contains("invalid arguments")
    );
    mcp.ok("snapshot_transition", json!({"ms": 0}));
    // The order (ADR 0041 §9): a second snapshot, moved first.
    mcp.ok("snapshot_save", json!({"name": "Bridge"}));
    let moved = mcp.ok("snapshot_move", json!({"name": "Bridge", "to": 0}));
    assert_eq!(moved["snapshots"][0]["name"], "Bridge", "{moved}");
    assert_eq!(
        mcp.ok("snapshot_list", json!({}))["snapshots"][1]["name"],
        "Első rész"
    );
    mcp.ok("snapshot_delete", json!({"name": "Bridge"}));
    mcp.ok("snapshot_delete", json!({"name": "Első rész"}));
    assert_eq!(mcp.ok("snapshot_list", json!({}))["snapshots"], json!([]));
    assert!(mcp.finish().success());
}

#[test]
fn revert() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-revert"), &[]);
    mcp.ok(
        "set_parameter",
        json!({"address": "/osc.freq", "value": 300}),
    );
    let reverted = mcp.ok("revert", json!({"address": "/osc.freq"}));
    assert_eq!(reverted["value"], 440.0);
    assert_eq!(control_base(&mut mcp, "/osc.freq"), 440.0);
    assert!(
        mcp.refused("revert", json!({"address": "/osc.freq"}))
            .contains("not-unsaved")
    );
    assert!(mcp.finish().success());
}

#[test]
fn patch() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-patch"), &[]);
    let patched = mcp.ok(
        "patch",
        json!({"ops": [
            {"op": "instance.add", "name": "lfo", "module": "std.lfo", "params": {"freq_hz": 2}},
            {"op": "connection.add", "from": "lfo.out", "to": "osc.freq", "scale": 10},
        ]}),
    );
    assert_eq!(patched["file"], "project.toml");
    assert!(patched["inverse"].is_array());
    let text = mcp.file("project.toml");
    assert!(
        text.contains("lfo = { module = \"std.lfo\", freq_hz = 2 }"),
        "{text}"
    );
    assert!(
        text.contains("{ from = \"lfo.out\", to = \"osc.freq\", scale = 10 }"),
        "{text}"
    );
    let stale = mcp.refusal(
        "patch",
        json!({"base": stale(), "ops": [{"op": "instance.remove", "name": "lfo"}]}),
    );
    assert_eq!(stale["code"], "conflict");
    assert!(mcp.finish().success());
}

#[test]
fn schematic_move() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-move"), &[]);
    let moved = mcp.ok(
        "schematic_move",
        json!({"instance": "osc", "x": 10.4, "y": -20}),
    );
    assert_eq!(moved["x"], 10);
    let text = mcp.file("ui/schematic.toml");
    assert!(text.contains("osc"), "{text}");
    assert!(mcp.finish().success());
}

#[test]
fn vendor() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-vendor"), &[]);
    let vendored = mcp.ok(
        "vendor",
        json!({"composite": "lib.tape_echo", "as": "echo"}),
    );
    assert!(
        vendored["copied"]
            .as_array()
            .unwrap()
            .contains(&json!("composites/echo.toml"))
    );
    assert!(mcp.dir.join("composites/echo.toml").is_file());
    let again = mcp.refused(
        "vendor",
        json!({"composite": "lib.tape_echo", "as": "echo"}),
    );
    assert!(again.contains("exists"), "{again}");
    assert!(mcp.finish().success());
}

#[test]
fn write_pattern() {
    let mut mcp = Mcp::started(&copy_of("studio", "tool-pattern"), &[]);
    let read = mcp.ok("read_file", json!({"file": "patterns/melody.toml"}));
    let text = read["text"].as_str().unwrap();
    let edited = format!("{text}\n# edited by the agent\n");
    let written = mcp.ok(
        "write_pattern",
        json!({"name": "melody", "text": edited, "base": read["base"]}),
    );
    assert_eq!(written["file"], "patterns/melody.toml");
    assert_eq!(mcp.file("patterns/melody.toml"), edited);
    let conflict = mcp.refusal(
        "write_pattern",
        json!({"name": "melody", "text": text, "base": read["base"]}),
    );
    assert_eq!(conflict["code"], "conflict");
    assert_eq!(conflict["text"], edited, "the current text");
    assert!(mcp.finish().success());
}

#[test]
fn write_panel() {
    let mut mcp = Mcp::started(&copy_of("studio", "tool-panel"), &[]);
    let read = mcp.ok("read_file", json!({"file": "ui/main.html"}));
    let written = mcp.ok(
        "write_panel",
        json!({"file": "main.html", "html": read["html"], "base": read["base"]}),
    );
    assert_eq!(written["created"], false);
    let refused = mcp.refusal(
        "write_panel",
        json!({"html": "<script>alert(1)</script>", "base": written["base"]}),
    );
    assert_eq!(refused["code"], "bad-html");
    assert!(mcp.finish().success());
}

#[test]
fn write_file() {
    let mut mcp = Mcp::started(&fixture("sine", "tool-write-file"), &[]);
    let read = mcp.ok("read_file", json!({"file": "project.toml"}));
    let text = read["text"].as_str().unwrap();
    let edited = text.replace("freq = 440", "freq = 330");
    let written = mcp.ok(
        "write_file",
        json!({"file": "project.toml", "text": edited, "base": read["base"]}),
    );
    assert_eq!(written["file"], "project.toml");
    assert_eq!(mcp.file("project.toml"), edited);
    let conflict = mcp.refusal(
        "write_file",
        json!({"file": "project.toml", "text": text, "base": read["base"]}),
    );
    assert_eq!(conflict["code"], "conflict");
    assert_eq!(conflict["text"], edited, "the current text");
    let broken = mcp.refusal(
        "write_file",
        json!({"file": "project.toml", "text": "schema_version = 1\n", "base": written["base"]}),
    );
    assert_eq!(broken["code"], "does-not-load");
    assert!(
        mcp.refused(
            "write_file",
            json!({"file": "ui/main.html", "text": "", "base": null})
        )
        .contains("write_panel")
    );
    assert_eq!(mcp.file("project.toml"), edited, "refusals write nothing");
    assert!(mcp.finish().success());
}
