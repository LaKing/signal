//! ADR 0037 test 4 (the text half) and the slot ops of `patch`: add, load,
//! Replace, unload, map and every interface edit write the expected text,
//! every comment outside the keys they write kept; a key removed from a
//! section takes its comment lines and trailing comment, which its undo
//! puts back; each undo puts the file back byte for byte (the tables it
//! made removed again) and its redo writes the edit again; a rename keeps
//! each key in its place and rewrites the wires, `map` keys, values and
//! `snapshot_exclude`; chained renames in one op are refused; removing a
//! wired or exported port is refused, naming them; untrusted restores
//! touch nothing but the slot's own keys.

use super::*;
use crate::slot::{ContentNames, ContentPort, Role};
use crate::{Project, SourceFile};

mod interfaces;
mod restores;

static NO_TEMPLATES: BTreeMap<String, Interface> = BTreeMap::new();

fn registry() -> signal_core::Registry {
    let mut registry = signal_core::Registry::new();
    signal_std::register(&mut registry).unwrap();
    registry
}

fn modules(module: &str) -> Option<Vec<String>> {
    let registry = registry();
    let t = registry.get(module)?;
    Some(
        t.descriptor
            .parameters
            .iter()
            .map(|p| p.name.to_owned())
            .collect(),
    )
}

/// What `std.gain` and `std.mix` offer, as the host's closure gives it.
fn content(load: &str) -> Option<ContentNames> {
    let registry = registry();
    let ports = signal_graph::ports_of(load, &[], &registry).ok()?;
    Some(ContentNames {
        ports: ports
            .iter()
            .map(|p| ContentPort {
                name: p.name.clone(),
                role: if p.parameter {
                    Role::Parameter
                } else if p.direction == signal_core::Direction::Out {
                    Role::Output
                } else {
                    Role::Input
                },
                shape: p.shape,
                rate: p.rate.get(),
                kind: p.kind,
            })
            .collect(),
        settable: ports
            .iter()
            .filter(|p| p.parameter)
            .map(|p| p.name.clone())
            .collect(),
    })
}

fn ctx() -> Context<'static> {
    Context {
        level: "",
        module: &modules,
        templates: &NO_TEMPLATES,
        content: &content,
        file: &no_file,
        source: &source,
        bound: &super::no_bindings,
    }
}

fn no_file(_: &str) -> Option<String> {
    None
}

/// What a `load` is copied from, as the host's closure gives it.
fn source(load: &str) -> Option<crate::inside::Source> {
    crate::inside::source(&[], load, &registry())
}

fn plans(text: &str) -> Result<(), String> {
    let project = Project::from_sources(vec![SourceFile {
        path: "project.toml".into(),
        text: text.to_owned(),
    }])
    .map_err(|d| format!("{d:?}"))?;
    project
        .plan(&registry())
        .map(|_| ())
        .map_err(|d| format!("{d:?}"))
}

/// `ops` on `text`; its undo back to `text` byte for byte; the redo to the
/// patched text again. Returns the patched text and the patch.
fn round_trip(text: &str, ops: &[Op]) -> (String, Patched) {
    let patched = apply(text, None, ops, &ctx()).unwrap_or_else(|e| panic!("{ops:?}: {e}"));
    let inverse: Vec<Op> =
        serde_json::from_str(&serde_json::to_string(&patched.inverse).unwrap()).unwrap();
    let undone =
        apply(&patched.text, None, &inverse, &ctx()).unwrap_or_else(|e| panic!("undo: {e}"));
    assert_eq!(undone.text, text, "the undo of {ops:?} is not byte-exact");
    let redone =
        apply(&undone.text, None, &undone.inverse, &ctx()).unwrap_or_else(|e| panic!("redo: {e}"));
    assert_eq!(redone.text, patched.text, "the redo of {ops:?} differs");
    (patched.text.clone(), patched)
}

const HOST: &str = r#"schema_version = 1

[project]
name = "slots"
sample_rate = 48000

[instances]
# the source
osc = { module = "std.sine_osc", freq = 220 }
fx = { slot = { inputs = { x = "audio" }, outputs = { y = "audio" } }, load = "std.gain", map = { x = "in", y = "out" } }
out = { module = "std.audio_out" }

[wiring]
connections = [
  { from = "osc.out", to = "fx.x" },   # into the slot
  { from = "fx.y", to = "out.l" },
  { from = "fx.y", to = "out.r" },
]
"#;

fn op(json: serde_json::Value) -> Op {
    serde_json::from_value(json).unwrap()
}

#[test]
fn the_fixture_plans() {
    plans(HOST).unwrap();
}

/// ADR 0038 §7: `device.add` with `capture` writes a capture slot, a
/// source of its role; exactly one of `play` and `capture`; a capture
/// layout not built is refused.
#[test]
fn a_capture_slot_is_added_and_undone() {
    let (text, _) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "device.add", "name": "input", "capture": "mono", "role": "input"}),
        )],
    );
    assert!(
        text.contains("input = { device = { capture = \"mono\", role = \"input\" } }\n"),
        "{text}"
    );
    plans(&text).unwrap();
    let refused = |json: serde_json::Value| {
        apply(HOST, None, &[op(json)], &ctx())
            .unwrap_err()
            .to_string()
    };
    assert!(
        refused(
            serde_json::json!({"op": "device.add", "name": "x", "capture": "5.1", "role": "x"})
        )
        .contains("not built yet")
    );
    assert!(
        refused(serde_json::json!({"op": "device.add", "name": "x", "play": "stereo", "capture": "mono", "role": "x"}))
            .contains("with `play` or `capture`")
    );
}

/// ADR 0038 §3 (M4.1): `device.add` writes a device slot (a layout and a
/// role, never hardware) and its connections in one patch; the undo puts
/// the file back byte for byte; what is not built, a bad role and a
/// composite level are refused.
#[test]
fn a_device_slot_is_added_with_its_connections_and_undone() {
    let (text, _) = round_trip(
        HOST,
        &[
            op(
                serde_json::json!({"op": "device.add", "name": "cue", "play": "stereo", "role": "cue"}),
            ),
            op(serde_json::json!({"op": "connection.add", "from": "fx.y", "to": "cue.l"})),
            op(serde_json::json!({"op": "connection.add", "from": "fx.y", "to": "cue.r"})),
        ],
    );
    assert!(
        text.contains(
            "out = { module = \"std.audio_out\" }\ncue = { device = { play = \"stereo\", role = \"cue\" } }\n"
        ),
        "{text}"
    );
    plans(&text).unwrap();
    let refused = |json: serde_json::Value, ctx: &Context<'_>| {
        apply(HOST, None, &[op(json)], ctx).unwrap_err().to_string()
    };
    assert!(
        refused(
            serde_json::json!({"op": "device.add", "name": "s", "play": "hexa", "role": "surround"}),
            &ctx()
        )
        .contains("not a layout")
    );
    assert!(
        refused(
            serde_json::json!({"op": "device.add", "name": "c", "play": "stereo", "role": "Cue"}),
            &ctx()
        )
        .contains("a role is")
    );
    assert!(
        refused(
            serde_json::json!({"op": "device.add", "name": "out", "play": "stereo", "role": "x"}),
            &ctx()
        )
        .contains("already has an instance `out`")
    );
    let composite = Context {
        level: "voice",
        ..ctx()
    };
    assert!(
        refused(
            serde_json::json!({"op": "device.add", "name": "c", "play": "stereo", "role": "cue"}),
            &composite
        )
        .contains("top-level instance")
    );
}

#[test]
fn a_slot_is_added_inline_and_undone() {
    let (text, _) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "slot.add", "name": "spare", "slot": "lib.voice"}),
        )],
    );
    assert!(
        text.contains("out = { module = \"std.audio_out\" }\nspare = { slot = \"lib.voice\" }\n"),
        "{text}"
    );
    plans(&text).unwrap();
    let (text, _) = round_trip(
        HOST,
        &[op(serde_json::json!({"op": "slot.add", "name": "blank"}))],
    );
    assert!(text.contains("blank = { slot = {} }\n"), "{text}");
    plans(&text).unwrap();
    let (text, _) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "slot.add", "name": "g", "slot": {"inputs": {"in": "audio"}, "outputs": {"out": "audio"}}, "load": "std.gain"}),
        )],
    );
    assert!(
        text.contains(
            "g = { slot = { inputs = { in = \"audio\" }, outputs = { out = \"audio\" } }, load = \"std.gain\" }\n"
        ),
        "{text}"
    );
    plans(&text).unwrap();
    // Refused: a taken name, a bad one, a number for `slot`.
    for bad in [
        serde_json::json!({"op": "slot.add", "name": "fx"}),
        serde_json::json!({"op": "slot.add", "name": "Fx"}),
        serde_json::json!({"op": "slot.add", "name": "z", "slot": 3}),
    ] {
        assert!(
            apply(HOST, None, &[op(bad.clone())], &ctx()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn unload_load_and_replace_write_load_and_keep_what_the_content_takes() {
    let (empty, _) = round_trip(
        HOST,
        &[op(serde_json::json!({"op": "slot.unload", "slot": "fx"}))],
    );
    assert!(
        empty.contains("fx = { slot = { inputs = { x = \"audio\" }, outputs = { y = \"audio\" } }, map = { x = \"in\", y = \"out\" } }\n"),
        "{empty}"
    );
    plans(&empty).unwrap();
    // Unloading an empty slot is refused.
    assert!(
        apply(
            &empty,
            None,
            &[op(serde_json::json!({"op": "slot.unload", "slot": "fx"}))],
            &ctx()
        )
        .is_err()
    );
    // Load again: the map is kept, it names std.gain's ports.
    let (loaded, patched) = round_trip(
        &empty,
        &[op(
            serde_json::json!({"op": "slot.load", "slot": "fx", "load": "std.gain"}),
        )],
    );
    assert!(patched.notes.is_empty(), "{:?}", patched.notes);
    assert!(
        loaded.contains("map = { x = \"in\", y = \"out\" }, load = \"std.gain\" }"),
        "{loaded}"
    );
    plans(&loaded).unwrap();
    // Replace with std.mix: no `in`, no `out` input... `out` is kept (mix has
    // an output `out`), `in` is removed, and the reply says so.
    let (replaced, patched) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "slot.load", "slot": "fx", "load": "std.mix"}),
        )],
    );
    assert_eq!(
        patched.notes,
        ["removed map.x = \"in\": `std.mix` has no such port"]
    );
    assert!(
        replaced.contains("load = \"std.mix\", map = { y = \"out\" } }"),
        "{replaced}"
    );
    plans(&replaced).unwrap();
    // An explicit map replaces the slot's.
    let (mapped, _) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "slot.load", "slot": "fx", "load": "std.mix", "map": {"x": "a", "y": "out"}}),
        )],
    );
    assert!(
        mapped.contains("map = { x = \"a\", y = \"out\" }"),
        "{mapped}"
    );
    plans(&mapped).unwrap();
    // Not a slot: refused.
    assert!(
        apply(
            HOST,
            None,
            &[op(
                serde_json::json!({"op": "slot.load", "slot": "osc", "load": "std.mix"})
            )],
            &ctx()
        )
        .is_err()
    );
}

/// ADR 0044 §7: `slot.voices` writes a count, a table with legato, or
/// removes the key; out-of-range values are refused.
#[test]
fn voices_is_written_and_removed() {
    let (text, _) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "slot.voices", "slot": "fx", "voices": 8}),
        )],
    );
    assert!(text.contains("voices = 8"), "{text}");
    let (text, _) = round_trip(
        &text,
        &[op(
            serde_json::json!({"op": "slot.voices", "slot": "fx", "voices": {"count": 1, "legato": true}}),
        )],
    );
    assert!(
        text.contains("voices = { count = 1, legato = true }"),
        "{text}"
    );
    // ADR 0044 §11: `sleep` only when off.
    let (text, _) = round_trip(
        &text,
        &[op(
            serde_json::json!({"op": "slot.voices", "slot": "fx", "voices": {"count": 2, "sleep": false}}),
        )],
    );
    assert!(
        text.contains("voices = { count = 2, sleep = false }"),
        "{text}"
    );
    let (text, _) = round_trip(
        &text,
        &[op(
            serde_json::json!({"op": "slot.voices", "slot": "fx", "voices": null}),
        )],
    );
    assert!(!text.contains("voices"), "{text}");
    for bad in [
        serde_json::json!(0),
        serde_json::json!(65),
        serde_json::json!(2.5),
        serde_json::json!({"count": 2, "sleep": "no"}),
        serde_json::json!({"count": 2, "spread": 1}),
        serde_json::json!("8"),
    ] {
        assert!(
            apply(
                HOST,
                None,
                &[op(
                    serde_json::json!({"op": "slot.voices", "slot": "fx", "voices": bad}),
                )],
                &ctx()
            )
            .is_err(),
            "{bad}"
        );
    }
}

#[test]
fn map_is_written_and_removed() {
    let (text, _) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "slot.map", "slot": "fx", "map": {"x": "in", "y": false}}),
        )],
    );
    assert!(text.contains("map = { x = \"in\", y = false }"), "{text}");
    let (text, _) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "slot.map", "slot": "fx", "map": {}}),
        )],
    );
    assert!(!text.contains("map ="), "{text}");
    // A key that is no slot port is refused.
    assert!(
        apply(
            HOST,
            None,
            &[op(
                serde_json::json!({"op": "slot.map", "slot": "fx", "map": {"nope": "in"}})
            )],
            &ctx()
        )
        .is_err()
    );
}

fn plan_dump(text: &str) -> String {
    let project = Project::from_sources(vec![SourceFile {
        path: "project.toml".into(),
        text: text.to_owned(),
    }])
    .unwrap();
    let planned = project.plan(&registry()).unwrap();
    serde_json::to_string(&planned.plan).unwrap()
}

/// ADR 0037 test 4: a rename (its wires and map key following) plans
/// byte-identically, and so does an edit that changes no match (a port's
/// group, a port nothing matches added); a retype that changes nothing but
/// presentation too.
#[test]
fn an_edit_that_changes_no_match_plans_byte_identically() {
    let before = plan_dump(HOST);
    for edit in [
        serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"x": "input", "y": "wet"}}),
        serde_json::json!({"op": "slot.interface", "slot": "fx", "retype": [{"name": "y", "group": "out", "unit": "V"}]}),
        serde_json::json!({"op": "slot.interface", "slot": "fx", "add": [{"name": "side", "role": "input", "kind": "audio"}]}),
        serde_json::json!({"op": "slot.interface", "slot": "fx", "add": [{"name": "volume", "role": "parameter"}]}),
    ] {
        let patched = apply(HOST, None, &[op(edit.clone())], &ctx()).unwrap();
        assert_eq!(plan_dump(&patched.text), before, "{edit}");
    }
    // Unloading changes the plan; loading the same content back restores it.
    let empty = apply(
        HOST,
        None,
        &[op(serde_json::json!({"op": "slot.unload", "slot": "fx"}))],
        &ctx(),
    )
    .unwrap();
    assert_ne!(plan_dump(&empty.text), before);
    let again = apply(
        &empty.text,
        None,
        &[op(
            serde_json::json!({"op": "slot.load", "slot": "fx", "load": "std.gain"}),
        )],
        &ctx(),
    )
    .unwrap();
    assert_eq!(plan_dump(&again.text), before);
}
