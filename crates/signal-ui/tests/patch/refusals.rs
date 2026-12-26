//! What a patch refuses, writing nothing.

use std::fs;

use serde_json::json;
use signal_ui::panel_write::sha256_hex;

use super::common::{Options, Transport, rig};
use super::{answer, base, patch, project_rig};

/// The listed errors, each writing nothing.
fn the_errors_write_nothing(transport: Transport) {
    let mut rig = rig(
        "patch-errors",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let file = rig.dir.join("project.toml");
    let original = fs::read_to_string(&file).unwrap();
    let current = base(&mut rig, &mut ws, 1, "");
    let cases = [
        (
            patch(
                "",
                &"0".repeat(64),
                json!([{"op": "instance.remove", "name": "b"}]),
            ),
            "conflict",
        ),
        (
            patch(
                "nope",
                &current,
                json!([{"op": "instance.remove", "name": "b"}]),
            ),
            "unknown-level",
        ),
        (
            patch(
                "",
                &current,
                json!([{"op": "instance.remove", "name": "nobody"}]),
            ),
            "unknown-instance",
        ),
        (
            patch(
                "",
                &current,
                json!([{"op": "connection.add", "from": "nobody.out", "to": "out.l"}]),
            ),
            "unknown-instance",
        ),
        (
            patch(
                "",
                &current,
                json!([{"op": "instance.add", "name": "x", "module": "std.nothing"}]),
            ),
            "unknown-module",
        ),
        (
            patch(
                "",
                &current,
                json!([{"op": "instance.add", "name": "X", "module": "std.svf"}]),
            ),
            "bad-value",
        ),
        (
            patch(
                "",
                &current,
                json!([{"op": "instance.add", "name": "a", "module": "std.svf"}]),
            ),
            "bad-value",
        ),
        // A connection already made.
        (
            patch(
                "",
                &current,
                json!([{"op": "connection.add", "from": "a.out", "to": "out.r"}]),
            ),
            "bad-value",
        ),
        // A second connection into an input (ADR 0054): `out.l` takes `sum.out`.
        (
            patch(
                "",
                &current,
                json!([{"op": "connection.add", "from": "a.out", "to": "out.l"}]),
            ),
            "fan-in",
        ),
        (
            patch(
                "",
                &current,
                json!([{"op": "connection.remove", "from": "b.out", "to": "out.r"}]),
            ),
            "bad-value",
        ),
        (patch("", &current, json!([])), "bad-message"),
        (
            patch(
                "",
                &current,
                json!([{"op": "instance.rename", "name": "a"}]),
            ),
            "bad-message",
        ),
        (
            json!({"type": "patch", "level": "", "ops": []}),
            "bad-message",
        ),
        // The compiler's verdict: no such port. Nothing is written.
        (
            patch(
                "",
                &current,
                json!([{"op": "connection.add", "from": "a.out", "to": "out.nothing"}]),
            ),
            "does-not-load",
        ),
        // The audio sink stays while playing, as a reload requires.
        (
            patch(
                "",
                &current,
                json!([{"op": "instance.remove", "name": "out"}]),
            ),
            "does-not-load",
        ),
    ];
    for (id, (message, code)) in cases.into_iter().enumerate() {
        let reply = answer(&mut rig, &mut ws, 10 + id as u64, message.clone());
        assert_eq!(reply["type"], "error", "{message}: {reply}");
        assert_eq!(reply["code"], code, "{message}: {reply}");
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            original,
            "{message} wrote"
        );
        assert!(!rig.dir.join("ui/schematic.toml").exists());
    }
    let conflict = answer(
        &mut rig,
        &mut ws,
        50,
        patch(
            "",
            &"0".repeat(64),
            json!([{"op": "instance.remove", "name": "b"}]),
        ),
    );
    assert_eq!(
        conflict["base"], current,
        "a conflict names the current SHA-256"
    );
    let refused = answer(
        &mut rig,
        &mut ws,
        51,
        patch(
            "",
            &current,
            json!([{"op": "connection.add", "from": "a.out", "to": "out.nothing"}]),
        ),
    );
    assert!(
        refused["diagnostics"][0]
            .as_str()
            .unwrap()
            .contains("unknown port"),
        "{refused}"
    );
    rig.finish();
}

/// `in-use`: an instance a composite exports, and instances panel bindings
/// name (at the top level, and inside a composite through every instance
/// of it). Nothing is written, and the references are named.
fn in_use_names_exports_and_panel_bindings(transport: Transport) {
    let mut rig = project_rig("patch-in-use", transport, "kick");
    let (mut ws, _) = rig.client();
    let graph = rig.request(&mut ws, 1, json!({"type": "graph"}), "graph");
    let (top, kick) = (
        graph["files"][""].as_str().unwrap().to_owned(),
        graph["files"]["kick"].as_str().unwrap().to_owned(),
    );
    let before = (
        fs::read_to_string(rig.dir.join("project.toml")).unwrap(),
        fs::read_to_string(rig.dir.join("composites/kick.toml")).unwrap(),
    );
    let refused = answer(
        &mut rig,
        &mut ws,
        2,
        patch(
            "kick",
            &kick,
            json!([{"op": "instance.remove", "name": "amp_env"}]),
        ),
    );
    assert_eq!(refused["code"], "in-use", "{refused}");
    let texts: Vec<&str> = refused["references"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["text"].as_str().unwrap())
        .collect();
    assert!(
        texts.contains(&"[exports] inputs.trigger = amp_env.trigger"),
        "{texts:?}"
    );
    assert!(
        texts.contains(&"[exports] parameters.decay = amp_env.decay_ms"),
        "{texts:?}"
    );
    let refused = answer(
        &mut rig,
        &mut ws,
        3,
        patch(
            "",
            &top,
            json!([{"op": "instance.remove", "name": "drums"}]),
        ),
    );
    assert_eq!(refused["code"], "in-use", "{refused}");
    let knob = &refused["references"][0];
    assert_eq!(knob["file"], "ui/main.html");
    assert_eq!(knob["text"], "/drums.kick_decay");
    assert!(knob["line"].as_u64().unwrap() > 1);
    let refused = answer(
        &mut rig,
        &mut ws,
        4,
        patch(
            "kick",
            &kick,
            json!([{"op": "instance.remove", "name": "dc"}]),
        ),
    );
    assert_eq!(refused["code"], "in-use");
    let texts: Vec<&str> = refused["references"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["text"].as_str().unwrap())
        .collect();
    assert!(
        texts.contains(&"/drums/kick/dc.out"),
        "the scope binds it through /drums/kick: {texts:?}"
    );
    assert_eq!(
        (
            fs::read_to_string(rig.dir.join("project.toml")).unwrap(),
            fs::read_to_string(rig.dir.join("composites/kick.toml")).unwrap(),
        ),
        before
    );
    rig.finish();
}

/// Positions are written only into the project's own `ui/`: a linked `ui/`
/// or `ui/schematic.toml` refuses a patch that moves one and
/// `schematic.move`, `write-failed`, writing nothing.
fn positions_are_never_written_through_a_link(transport: Transport) {
    let mut rig = project_rig("patch-linked-ui", transport, "kick");
    let (mut ws, _) = rig.client();
    let top = base(&mut rig, &mut ws, 1, "");
    let file = rig.dir.join("project.toml");
    let original = fs::read_to_string(&file).unwrap();
    let outside = rig.dir.parent().unwrap().join("outside-ui");
    fs::rename(rig.dir.join("ui"), &outside).unwrap();
    std::os::unix::fs::symlink(&outside, rig.dir.join("ui")).unwrap();
    let svf = json!([{"op": "instance.add", "name": "svf", "module": "std.svf", "x": 10, "y": 20}]);
    let refused = answer(&mut rig, &mut ws, 2, patch("", &top, svf.clone()));
    assert_eq!(refused["code"], "write-failed", "{refused}");
    let moved = json!({"type": "schematic.move", "level": "", "instance": "lfo", "x": 1, "y": 2});
    let refused = answer(&mut rig, &mut ws, 3, moved.clone());
    assert_eq!(refused["code"], "write-failed", "{refused}");
    let reset = json!({"type": "schematic.reset"});
    let refused = answer(&mut rig, &mut ws, 4, reset);
    assert_eq!(refused["code"], "write-failed", "{refused}");
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    assert!(!outside.join("schematic.toml").exists());
    // A real `ui/` holding a linked `ui/schematic.toml`.
    fs::remove_file(rig.dir.join("ui")).unwrap();
    fs::rename(&outside, rig.dir.join("ui")).unwrap();
    let target = rig.dir.parent().unwrap().join("outside-schematic.toml");
    let positions = "[top]\nlfo = { x = 5, y = 6 }\n";
    fs::write(&target, positions).unwrap();
    std::os::unix::fs::symlink(&target, rig.dir.join("ui/schematic.toml")).unwrap();
    let refused = answer(&mut rig, &mut ws, 5, patch("", &top, svf));
    assert_eq!(refused["code"], "write-failed", "{refused}");
    let refused = answer(&mut rig, &mut ws, 6, moved);
    assert_eq!(refused["code"], "write-failed", "{refused}");
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    assert_eq!(fs::read_to_string(&target).unwrap(), positions);
    // A patch that moves no position still writes.
    let scaled = json!([{"op": "connection.scale", "from": "lfo.out", "to": "drums.kick_decay", "scale": 60}]);
    rig.request(&mut ws, 7, patch("", &top, scaled), "patched");
    assert_eq!(fs::read_to_string(&target).unwrap(), positions);
    rig.finish();
}

/// ADR 0040 (review of the audit fix): a `schematic.move` from another
/// process lands after a patch that moves a position read
/// `ui/schematic.toml` and before it takes the project's writer lock (the
/// test hook runs then). The patch is a `conflict` and writes nothing: the
/// other writer's positions and `project.toml` stay. Read again, the same
/// patch is written and keeps them.
fn a_position_written_meanwhile_is_a_conflict(transport: Transport) {
    let mut rig = project_rig("patch-positions-meanwhile", transport, "kick");
    let (mut ws, _) = rig.client();
    let top = base(&mut rig, &mut ws, 1, "");
    let file = rig.dir.join("project.toml");
    let original = fs::read_to_string(&file).unwrap();
    let schematic = rig.dir.join("ui/schematic.toml");
    let theirs = "[top]\nlfo = { x = 5, y = 6 }\n";
    let hooked = schematic.clone();
    rig.host().set_before_lock(Some(Box::new(move || {
        fs::create_dir_all(hooked.parent().unwrap()).unwrap();
        fs::write(&hooked, theirs).unwrap();
    })));
    let svf = json!([{"op": "instance.add", "name": "svf", "module": "std.svf", "x": 10, "y": 20}]);
    let refused = answer(&mut rig, &mut ws, 2, patch("", &top, svf.clone()));
    assert_eq!(refused["code"], "conflict", "{refused}");
    // The conflict's shape: the level's file and its current base, which
    // the client builds the patch on again.
    assert_eq!(refused["file"], "project.toml", "{refused}");
    assert_eq!(refused["base"], json!(top), "{refused}");
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    assert_eq!(fs::read_to_string(&schematic).unwrap(), theirs);
    rig.host().set_before_lock(None);
    rig.request(&mut ws, 3, patch("", &top, svf), "patched");
    let positions = fs::read_to_string(&schematic).unwrap();
    assert!(
        positions.contains("lfo = { x = 5, y = 6 }") && positions.contains("svf"),
        "{positions}"
    );
    rig.finish();
}

/// At a composite level of a project that does not load now, the edited
/// project still names the removal's references: `in-use`, not written.
fn in_use_holds_when_the_project_does_not_load(transport: Transport) {
    let mut rig = project_rig("patch-in-use-unloaded", transport, "kick");
    let (mut ws, _) = rig.client();
    let file = rig.dir.join("composites/kick.toml");
    // An empty `gpu` pin: the project does not load until `ghost` goes.
    let broken = fs::read_to_string(&file).unwrap().replace(
        "feedback = { module = \"std.unit_delay\" }\n",
        "feedback = { module = \"std.unit_delay\" }\nghost = { module = \"std.mul\", gpu = \"\" }\n",
    );
    fs::write(&file, &broken).unwrap();
    let ops = json!([{"op": "instance.remove", "name": "ghost"},
        {"op": "instance.remove", "name": "dc"}]);
    let base = sha256_hex(broken.as_bytes());
    let refused = answer(&mut rig, &mut ws, 1, patch("kick", &base, ops));
    assert_eq!(refused["code"], "in-use", "{refused}");
    let texts: Vec<&str> = refused["references"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["text"].as_str().unwrap())
        .collect();
    assert!(
        texts.contains(&"[exports] outputs.out = dc.out"),
        "{texts:?}"
    );
    assert!(texts.contains(&"/drums/kick/dc.out"), "{texts:?}");
    assert_eq!(fs::read_to_string(&file).unwrap(), broken);
    rig.finish();
}

crate::both!(
    the_errors_write_nothing,
    in_use_names_exports_and_panel_bindings,
    positions_are_never_written_through_a_link,
    a_position_written_meanwhile_is_a_conflict,
    in_use_holds_when_the_project_does_not_load,
);
