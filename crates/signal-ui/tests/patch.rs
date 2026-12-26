//! M2.9-3 (ADR 0026 §6): `patch`, `modules` and `graph.files` in `signal
//! ui`, over both transports, on copies of the committed projects (never
//! the projects themselves): every op in one patch, its inverse and that
//! inverse's inverse byte for byte on kick, pulse, physical-av and the kick
//! composite; the errors; `in-use` for an export and for a panel binding;
//! the live reload of a patch heard on the meters; the size refusal; the
//! `graph` push after a commit. (Stopped, and a `.signal` project edited:
//! `app_mode.rs`; the text edit itself: `signal-project`'s patch tests.)

mod common;

use std::fs;

use common::{Options, Rig, Transport, Ws, receive, rig, root, send};
use serde_json::{Value, json};
use signal_ui::panel_write::sha256_hex;

#[path = "patch/refusals.rs"]
mod refusals;

fn project_rig(name: &str, transport: Transport, project: &str) -> Rig {
    rig(
        name,
        Options {
            transport,
            project: Some(root().join("projects").join(project)),
            ..Options::default()
        },
    )
}

/// The reply to `id`, whatever its type (a `patched` or an `error`).
fn answer(rig: &mut Rig, ws: &mut Ws, id: u64, message: Value) -> Value {
    let mut message = message;
    message["id"] = json!(id);
    send(ws, message);
    rig.wait(ws, "the reply", |got| {
        got.json()
            .filter(|v| v.get("id") == Some(&json!(id)))
            .cloned()
    })
}

fn base(rig: &mut Rig, ws: &mut Ws, id: u64, level: &str) -> String {
    let graph = rig.request(ws, id, json!({"type": "graph"}), "graph");
    graph["files"][level].as_str().unwrap().to_owned()
}

fn patch(level: &str, base: &str, ops: Value) -> Value {
    json!({"type": "patch", "level": level, "base": base, "ops": ops})
}

/// Every op of the issue in one patch on a copy of `project` at `level`,
/// then its inverse, then that inverse's inverse: the file byte for byte,
/// and `ui/schematic.toml` (absent in the copies) gone again after the undo.
fn round_trip(transport: Transport, project: &str, level: &str, ops: Value) {
    let mut rig = project_rig(&format!("patch-{project}-{level}"), transport, project);
    let (mut ws, _) = rig.client();
    let file = if level.is_empty() {
        rig.dir.join("project.toml")
    } else {
        rig.dir.join(format!("composites/{level}.toml"))
    };
    let original = fs::read_to_string(&file).unwrap();
    let project_toml = fs::read_to_string(rig.dir.join("project.toml")).unwrap();
    let schematic = rig.dir.join("ui/schematic.toml");
    assert!(!schematic.exists());
    let first = base(&mut rig, &mut ws, 1, level);
    assert_eq!(first, sha256_hex(original.as_bytes()));
    let patched = rig.request(&mut ws, 2, patch(level, &first, ops), "patched");
    let after = fs::read_to_string(&file).unwrap();
    assert_ne!(after, original);
    assert_eq!(patched["base"], sha256_hex(after.as_bytes()));
    assert_eq!(patched["level"], level);
    assert!(
        fs::read_to_string(&schematic)
            .unwrap()
            .contains("svf = { x = 100, y = -40 }")
    );
    if !level.is_empty() {
        assert_eq!(
            fs::read_to_string(rig.dir.join("project.toml")).unwrap(),
            project_toml,
            "a composite patch writes its own file only"
        );
    }
    // Undo: the inverse, with the new base.
    let undone = rig.request(
        &mut ws,
        3,
        patch(
            level,
            patched["base"].as_str().unwrap(),
            patched["inverse"].clone(),
        ),
        "patched",
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        original,
        "{project} {level}: undo"
    );
    assert!(
        !schematic.exists(),
        "the position file the patch made is gone again"
    );
    // Redo: the undo's inverse.
    rig.request(
        &mut ws,
        4,
        patch(
            level,
            undone["base"].as_str().unwrap(),
            undone["inverse"].clone(),
        ),
        "patched",
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        after,
        "{project} {level}: redo"
    );
    rig.finish();
}

fn every_op_round_trips_on_kick_pulse_physical_av_and_a_composite(transport: Transport) {
    // Each wire into the new svf's free input (ADR 0054: the files' inputs may each take one already).
    let svf = json!({"op": "instance.add", "name": "svf", "module": "std.svf", "params": {"cutoff_hz": 800}, "x": 100, "y": -40});
    round_trip(
        transport,
        "kick",
        "",
        json!([svf, {"op": "connection.add", "from": "lfo.out", "to": "svf.in", "scale": 0.5},
            {"op": "connection.scale", "from": "lfo.out", "to": "drums.kick_decay", "scale": 60},
            {"op": "connection.scale", "from": "accent.out", "to": "drums.kick_drive", "scale": 1},
            {"op": "instance.remove", "name": "accent"},
            {"op": "connection.remove", "from": "transport.beat", "to": "trigger.a"}]),
    );
    round_trip(
        transport,
        "pulse",
        "",
        json!([svf, {"op": "connection.add", "from": "osc.out", "to": "svf.in"},
            {"op": "connection.scale", "from": "env.out", "to": "cutoff_mod.a", "scale": 1000},
            {"op": "instance.remove", "name": "drift"},
            {"op": "connection.remove", "from": "osc.out", "to": "filter.in"}]),
    );
    round_trip(
        transport,
        "physical-av",
        "",
        json!([svf, {"op": "connection.add", "from": "env.out", "to": "svf.in"},
            {"op": "connection.scale", "from": "env.out", "to": "sparks.rate", "scale": 2000},
            {"op": "instance.remove", "name": "kicks"},
            {"op": "connection.remove", "from": "transport.beat", "to": "hub.in"}]),
    );
    round_trip(
        transport,
        "kick",
        "kick",
        json!([svf, {"op": "connection.add", "from": "osc.out", "to": "svf.in"},
            {"op": "connection.scale", "from": "pitch_env.out", "to": "osc.freq", "scale": 100},
            {"op": "instance.remove", "name": "feedback"},
            {"op": "connection.remove", "from": "amp_env.out", "to": "vca.b"}]),
    );
}

const SILENT: &str = r#"schema_version = 1

[project]
name = "silent"
sample_rate = 48000
seed = 1

[instances]
a = { module = "std.sine_osc", freq = 440 }
out = { module = "std.audio_out", gain = 0.5 }
"#;

/// A copy with nothing connected to the sink is silent; a patch connecting
/// it is applied live by the watch's reload, and the meters hear it.
fn a_patch_is_heard_after_the_reload(transport: Transport) {
    let mut rig = rig(
        "patch-live",
        Options {
            transport,
            ..Options::default()
        },
    );
    fs::write(rig.dir.join("project.toml"), SILENT).unwrap();
    let (mut ws, _) = rig.client();
    // The watch reloads the silent project first.
    rig.wait(&mut ws, "the silent project", |got| {
        got.of("graph")
            .filter(|g| {
                g["top"]["instances"]
                    .as_array()
                    .is_some_and(|i| i.len() == 2)
            })
            .cloned()
    });
    let meters = rig.request(
        &mut ws,
        1,
        json!({"type": "subscribe", "stream": "meters", "rate": 30}),
        "subscribed",
    );
    let sub = meters["sub"].as_u64().unwrap();
    for _ in 0..3 {
        let frame = rig.wait(&mut ws, "a silent meter frame", |got| got.frame(1, sub));
        assert!(
            frame.f32s().iter().all(|v| *v == 0.0),
            "silent: {:?}",
            frame.f32s()
        );
    }
    let current = base(&mut rig, &mut ws, 2, "");
    rig.request(
        &mut ws,
        3,
        patch("", &current, json!([{"op": "connection.add", "from": "a.out", "to": "out.l"}, {"op": "connection.add", "from": "a.out", "to": "out.r"}])),
        "patched",
    );
    rig.wait(&mut ws, "the reload", |got| got.of("reload").cloned());
    rig.wait(&mut ws, "a graph with the connections", |got| {
        got.of("graph")
            .filter(|g| {
                g["top"]["connections"]
                    .as_array()
                    .is_some_and(|c| c.len() == 2)
            })
            .cloned()
    });
    let heard = rig.wait(&mut ws, "a nonzero meter frame", |got| {
        got.frame(1, sub)
            .filter(|f| f.f32s()[0] > 0.0)
            .map(|f| f.f32s())
    });
    assert!(heard[0] > 0.1, "{heard:?}");
    rig.finish();
}

/// `modules`: the registry's types, then the project's composites and the
/// built-in library's (M2.10-4 review), each in name order, ports and
/// parameters as `graph` gives them (without `address`), the same reply
/// every time.
fn modules_is_deterministic(transport: Transport) {
    let mut rig = project_rig("patch-modules", transport, "pulse");
    let (mut ws, _) = rig.client();
    let first = rig.request(&mut ws, 1, json!({"type": "modules"}), "modules");
    let second = rig.request(&mut ws, 2, json!({"type": "modules"}), "modules");
    let strip = |mut v: Value| {
        v.as_object_mut().unwrap().remove("id");
        v
    };
    assert_eq!(strip(first.clone()), strip(second));
    let names: Vec<&str> = first["primitives"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["module"].as_str().unwrap())
        .collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted);
    assert!(
        names.contains(&"std.svf")
            && !names
                .iter()
                .any(|n| n.starts_with("lab.") || n.starts_with("core."))
    );
    // Pulse has no composites of its own: only the library's, every one
    // marked `library`, in name order, as `signal modules` lists them.
    let library: Vec<&Value> = first["composites"].as_array().unwrap().iter().collect();
    assert!(
        library
            .iter()
            .all(|c| c["library"] == true && c["composite"] == true)
    );
    let library_names: Vec<&str> = library
        .iter()
        .map(|c| c["module"].as_str().unwrap())
        .collect();
    let builtin: Vec<String> = signal_project::Library::builtin()
        .names()
        .map(|n| format!("lib.{n}"))
        .collect();
    assert_eq!(library_names, builtin);
    let echo = library
        .iter()
        .find(|c| c["module"] == "lib.tape_echo")
        .unwrap();
    assert_eq!(echo["category"], "delay");
    // A composite's `inside` only when asked for (the Add module browser).
    assert!(echo.get("inside").is_none());
    let inside = rig.request(
        &mut ws,
        4,
        json!({"type": "modules", "inside": true}),
        "modules",
    );
    let echo_inside = inside["composites"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["module"] == "lib.tape_echo")
        .unwrap();
    assert!(
        !echo_inside["inside"]["instances"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let mut without = echo_inside.clone();
    without.as_object_mut().unwrap().remove("inside");
    assert_eq!(&&without, echo, "the rest is the same reply");
    let refused = rig.request(
        &mut ws,
        5,
        json!({"type": "modules", "inside": "yes"}),
        "error",
    );
    assert_eq!(refused["code"], "bad-message");
    assert!(echo["description"].as_str().unwrap().contains("feedback"));
    assert!(echo.get("reference_for").is_none());
    assert!(echo["ports"][0].get("address").is_none());
    let references: Vec<(&str, &str)> = library
        .iter()
        .filter_map(|c| Some((c["module"].as_str()?, c["reference_for"].as_str()?)))
        .collect();
    assert_eq!(references.len(), 7);
    assert!(references.contains(&("lib.svf_core", "std.svf")));
    // std.svf as graph shows pulse's filter, without addresses.
    let graph = rig.request(&mut ws, 3, json!({"type": "graph"}), "graph");
    let filter = graph["top"]["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == "filter")
        .unwrap()
        .clone();
    let svf = first["primitives"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["module"] == "std.svf")
        .unwrap()
        .clone();
    let unaddressed = |list: &Value| -> Vec<Value> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|p| {
                let mut p = p.clone();
                p.as_object_mut().unwrap().remove("address");
                p
            })
            .collect()
    };
    assert_eq!(unaddressed(&filter["ports"]), unaddressed(&svf["ports"]));
    assert_eq!(
        unaddressed(&filter["parameters"]),
        unaddressed(&svf["parameters"])
    );
    assert!(svf["ports"][0].get("address").is_none());
    // ADR 0027 §1: a primitive's palette group (M2.10-1).
    assert_eq!(svf["category"], "filter");
    let div = first["primitives"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["module"] == "std.div")
        .unwrap();
    assert_eq!(div["category"], "core");
    // ADR 0027 §6: a primitive's description is its rustdoc summary with
    // its formula, which the palette and the sidebar show.
    let add = first["primitives"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["module"] == "std.add")
        .unwrap();
    assert_eq!(
        add["description"],
        "Adds its two signal inputs: out = a + b."
    );
    rig.finish();
    let mut rig = project_rig("patch-modules-kick", transport, "kick");
    let (mut ws, _) = rig.client();
    let kick = rig.request(&mut ws, 1, json!({"type": "modules"}), "modules");
    let composites: Vec<&str> = kick["composites"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["module"].as_str().unwrap())
        .collect();
    // The project's composites first, then the library's.
    assert_eq!(composites[..2], ["drums", "kick"]);
    assert!(composites[2..].iter().all(|c| c.starts_with("lib.")));
    // A project composite has no category: the key is absent.
    assert!(
        kick["composites"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c.get("library").is_none())
            .all(|c| c.get("category").is_none())
    );
    rig.finish();
}

/// A removal whose undo would not fit a client message (a 70 000-byte
/// comment above it) is refused before anything is written; a commit's
/// write pushes `graph` with the file's new SHA-256.
fn an_undo_too_large_is_refused_and_a_commit_pushes_files(transport: Transport) {
    let mut rig = rig(
        "patch-size",
        Options {
            transport,
            ..Options::default()
        },
    );
    let file = rig.dir.join("project.toml");
    let big = format!("# {}\n", "x".repeat(70_000));
    let text = common::TONE.replace("b = { module", &format!("{big}b = {{ module"));
    fs::write(&file, &text).unwrap();
    let (mut ws, _) = rig.client();
    rig.wait(&mut ws, "the graph of the edited file", |got| {
        got.of("graph")
            .filter(|g| g["files"][""] == sha256_hex(text.as_bytes()))
            .cloned()
    });
    let refused = answer(
        &mut rig,
        &mut ws,
        1,
        patch(
            "",
            &sha256_hex(text.as_bytes()),
            json!([{"op": "instance.remove", "name": "b"}]),
        ),
    );
    assert_eq!(refused["code"], "bad-value", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("over the 64 KiB limit"),
        "{refused}"
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
    // A small removal from the same file is written.
    let patched = answer(
        &mut rig,
        &mut ws,
        2,
        patch(
            "",
            &sha256_hex(text.as_bytes()),
            json!([{"op": "instance.remove", "name": "env"}]),
        ),
    );
    assert_eq!(patched["type"], "patched", "{patched}");
    // A commit writes project.toml: graph.files follows it (pushed before
    // the commit's reply).
    let before = fs::read_to_string(&file).unwrap();
    send(
        &mut ws,
        json!({"type": "commit", "id": 3, "address": "/out.gain", "value": 0.25}),
    );
    let pushed = rig.wait(&mut ws, "graph after the commit", |got| {
        got.of("graph")
            .filter(|g| g.get("id").is_none() && g["files"][""] != sha256_hex(before.as_bytes()))
            .cloned()
    });
    let written = fs::read_to_string(&file).unwrap();
    assert_ne!(written, before);
    assert_eq!(pushed["files"][""], sha256_hex(written.as_bytes()));
    while receive(&mut ws).is_some() {}
    rig.finish();
}

/// auditor-1-008: two copies whose folders have the same name (`project`)
/// and whose projects have the same name are different projects to the
/// page: `graph.projectId` differs (and carries no path).
fn same_named_copies_have_different_project_ids(transport: Transport) {
    let ids: Vec<(String, String, String)> = ["patch-id-a", "patch-id-b"]
        .into_iter()
        .map(|name| {
            let mut rig = project_rig(name, transport, "kick");
            let (mut ws, _) = rig.client();
            let graph = rig.request(&mut ws, 1, json!({"type": "graph"}), "graph");
            let again = rig.request(&mut ws, 2, json!({"type": "graph"}), "graph");
            assert_eq!(
                graph["projectId"], again["projectId"],
                "stable for one project"
            );
            rig.finish();
            (
                graph["folder"].as_str().unwrap().to_owned(),
                graph["project"].as_str().unwrap().to_owned(),
                graph["projectId"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        (&ids[0].0, &ids[0].1),
        (&ids[1].0, &ids[1].1),
        "same folder and project name"
    );
    assert_ne!(ids[0].2, ids[1].2);
    assert_eq!(ids[0].2.len(), 64);
    assert!(
        ids[0].2.chars().all(|c| c.is_ascii_hexdigit()),
        "opaque, no path"
    );
}

/// M2.10-4 review: the palette adds a library composite as any type: the
/// patch writes `module = "lib.tape_echo"` with its parameter, the project
/// reloads with the instance (its interface in `graph`), and the undo
/// restores the file byte for byte.
fn a_library_composite_is_added_by_a_patch(transport: Transport) {
    let mut rig = project_rig("patch-library", transport, "kick");
    let (mut ws, _) = rig.client();
    let file = rig.dir.join("project.toml");
    let original = fs::read_to_string(&file).unwrap();
    let first = base(&mut rig, &mut ws, 1, "");
    let patched = rig.request(
        &mut ws,
        2,
        patch(
            "",
            &first,
            json!([{"op": "instance.add", "name": "echo", "module": "lib.tape_echo",
                "params": {"time_ms": 300}, "x": 10, "y": 20},
                {"op": "connection.add", "from": "drums.out", "to": "echo.in", "scale": 0.25}]),
        ),
        "patched",
    );
    let after = fs::read_to_string(&file).unwrap();
    assert!(
        after.contains("echo = { module = \"lib.tape_echo\", time_ms = 300 }"),
        "{after}"
    );
    let base_after = patched["base"].as_str().unwrap().to_owned();
    let graph = rig.wait(&mut ws, "the graph with the library instance", |got| {
        got.of("graph")
            .filter(|g| g["files"][""] == base_after.as_str())
            .cloned()
    });
    let echo = graph["top"]["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == "echo")
        .unwrap_or_else(|| panic!("{graph}"))
        .clone();
    assert_eq!(echo["module"], "lib.tape_echo");
    assert!(
        echo["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "time_ms")
    );
    rig.request(
        &mut ws,
        3,
        patch("", &base_after, patched["inverse"].clone()),
        "patched",
    );
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    rig.finish();
}

/// External review, finding 2: client A scales a wire 1 → 2, client B then
/// scales it to 3, and A's undo (its inverse, sent with the newest base) is
/// refused as `changed`: B's newer edit is kept, nothing is written. An
/// undo across an unrelated edit of B's (another wire, a new instance)
/// still undoes A's own change and keeps B's.
fn an_undo_over_another_clients_newer_edit_is_refused(transport: Transport) {
    let mut rig = project_rig("patch-two-clients", transport, "kick");
    let (mut a, _) = rig.client();
    let (mut b, _) = rig.client();
    let file = rig.dir.join("project.toml");
    let original = fs::read_to_string(&file).unwrap();
    let scale = |wire: (&str, &str), scale: f64| json!([{"op": "connection.scale", "from": wire.0, "to": wire.1, "scale": scale}]);
    let decay = ("lfo.out", "drums.kick_decay");
    let drive = ("accent.out", "drums.kick_drive");

    let first = base(&mut rig, &mut a, 1, "");
    let mine = rig.request(&mut a, 2, patch("", &first, scale(decay, 2.0)), "patched");
    let theirs_base = base(&mut rig, &mut b, 3, "");
    rig.request(
        &mut b,
        4,
        patch("", &theirs_base, scale(decay, 3.0)),
        "patched",
    );
    let with_theirs = fs::read_to_string(&file).unwrap();
    // A's undo, on the newest base (as the page adopts it from `graph`).
    let newest = base(&mut rig, &mut a, 5, "");
    assert_eq!(newest, sha256_hex(with_theirs.as_bytes()));
    let refused = answer(
        &mut rig,
        &mut a,
        6,
        patch("", &newest, mine["inverse"].clone()),
    );
    assert_eq!(refused["type"], "error", "{refused}");
    assert_eq!(refused["code"], "changed", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("changed elsewhere"),
        "{refused}"
    );
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        with_theirs,
        "B's edit kept"
    );

    // Unrelated edits: A scales one wire, B another and adds an instance;
    // A's undo puts back its own wire alone.
    let start = fs::read_to_string(&file).unwrap();
    let mine = rig.request(&mut a, 7, patch("", &newest, scale(drive, 5.0)), "patched");
    let theirs_base = base(&mut rig, &mut b, 8, "");
    let theirs = json!([{"op": "connection.scale", "from": decay.0, "to": decay.1, "scale": 4},
        {"op": "instance.add", "name": "svf", "module": "std.svf"}]);
    rig.request(&mut b, 9, patch("", &theirs_base, theirs), "patched");
    let newest = base(&mut rig, &mut a, 10, "");
    rig.request(
        &mut a,
        11,
        patch("", &newest, mine["inverse"].clone()),
        "patched",
    );
    let undone = fs::read_to_string(&file).unwrap();
    let expected = |text: &str| {
        let wires = |t: &str| {
            t.lines()
                .filter(|l| l.contains("accent.out"))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        wires(text)
    };
    assert_eq!(expected(&undone), expected(&start), "A's wire undone");
    assert!(undone.contains("scale = 4"), "B's wire kept");
    assert!(undone.contains("svf = "), "B's instance kept");
    assert_ne!(undone, original);
    rig.finish();
}

both!(
    a_library_composite_is_added_by_a_patch,
    same_named_copies_have_different_project_ids,
    every_op_round_trips_on_kick_pulse_physical_av_and_a_composite,
    a_patch_is_heard_after_the_reload,
    modules_is_deterministic,
    an_undo_too_large_is_refused_and_a_commit_pushes_files,
    an_undo_over_another_clients_newer_edit_is_refused,
);
