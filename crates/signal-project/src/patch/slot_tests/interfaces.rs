//! A slot's interface edited.

use super::{HOST, ctx, op, plan_dump, plans, round_trip};
use crate::patch::*;

#[test]
fn interface_edits_add_remove_retype_and_rename() {
    // Add a parameter, then a value set on it plays (std.gain's db).
    let (text, _) = round_trip(
        HOST,
        &[op(serde_json::json!({"op": "slot.interface", "slot": "fx",
            "add": [{"name": "volume", "role": "parameter", "unit": "dB"}]}))],
    );
    assert!(
        text.contains("parameters = { volume = { unit = \"dB\" } }"),
        "{text}"
    );
    plans(&text).unwrap();
    // Retype: y becomes a control output of rate 1 with a group.
    let (text, _) = round_trip(
        HOST,
        &[op(serde_json::json!({"op": "slot.interface", "slot": "fx",
            "retype": [{"name": "y", "kind": "audio", "group": "out"}]}))],
    );
    assert!(
        text.contains("outputs = { y = { kind = \"audio\", group = \"out\" } }"),
        "{text}"
    );
    plans(&text).unwrap();
    // Remove a wired port: refused, naming the wires.
    let refused = apply(
        HOST,
        None,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "remove": ["y"]}),
        )],
        &ctx(),
    )
    .unwrap_err();
    assert_eq!(refused.code, "in-use");
    assert!(refused.message.contains("fx.y → out.l") && refused.message.contains("fx.y → out.r"));
    // With its wires, and its map key; undone byte for byte.
    let (text, _) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "remove": ["y"], "removeWires": true}),
        )],
    );
    assert!(!text.contains("fx.y") && !text.contains("y = "), "{text}");
    assert!(text.contains("map = { x = \"in\" }"), "{text}");
    plans(&text).unwrap();
    // Rename x → input: the wire, the map key and its comment follow.
    let (text, patched) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"x": "input"}}),
        )],
    );
    assert!(
        text.contains("{ from = \"osc.out\", to = \"fx.input\" },   # into the slot"),
        "{text}"
    );
    assert!(
        text.contains("map = { input = \"in\", y = \"out\" }"),
        "{text}"
    );
    assert!(text.contains("inputs = { input = \"audio\" }"), "{text}");
    assert_eq!(
        patched.renamed,
        [("fx.x".to_owned(), "fx.input".to_owned())]
    );
    assert!(text.contains("# the source"), "{text}");
    plans(&text).unwrap();
    // A rename onto a taken name, an unknown port: refused.
    for bad in [
        serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"x": "y"}}),
        serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"nope": "z"}}),
        serde_json::json!({"op": "slot.interface", "slot": "fx", "add": [{"name": "from", "role": "input"}]}),
        serde_json::json!({"op": "slot.interface", "slot": "fx", "add": [{"name": "k", "role": "input", "kind": "loud"}]}),
    ] {
        assert!(
            apply(HOST, None, &[op(bad.clone())], &ctx()).is_err(),
            "{bad}"
        );
    }
}

const TEMPLATED: &str = r#"schema_version = 1

[project]
name = "templated"
sample_rate = 48000

[instances]
synth = { slot = "lib.voice" }
out = { module = "std.audio_out" }

[wiring]
connections = []
"#;

#[test]
fn template_ports_are_removed_through_remove_and_detach_writes_them_inline() {
    // Adding to a template's slot keeps `from`.
    let (text, _) = round_trip(
        TEMPLATED,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "synth",
            "add": [{"name": "cv", "role": "input", "kind": "control"}]}),
        )],
    );
    assert!(
        text.contains("synth = { slot = { from = \"lib.voice\", inputs = { cv = \"control\" } } }"),
        "{text}"
    );
    plans(&text).unwrap();
    // Removing a template's port names it in `remove`.
    let (text, _) = round_trip(
        TEMPLATED,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "synth", "remove": ["velocity"]}),
        )],
    );
    assert!(
        text.contains("synth = { slot = { from = \"lib.voice\", remove = [\"velocity\"] } }"),
        "{text}"
    );
    plans(&text).unwrap();
    // Adding it back takes it out of `remove`.
    let patched = apply(
        &text,
        None,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "synth",
            "add": [{"name": "velocity", "role": "input", "kind": "control"}]}),
        )],
        &ctx(),
    )
    .unwrap();
    assert!(!patched.text.contains("remove"), "{}", patched.text);
    plans(&patched.text).unwrap();
    // Detach: the resolved interface inline, no `from`.
    let (text, _) = round_trip(
        TEMPLATED,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "synth", "detach": true}),
        )],
    );
    assert!(!text.contains("from"), "{text}");
    assert!(text.contains("outputs = { out = \"audio\" }"), "{text}");
    plans(&text).unwrap();
    // Set to a template alone.
    let (text, _) = round_trip(
        HOST,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "template": "lib.instrument"}),
        )],
    );
    assert!(text.contains("fx = { slot = \"lib.instrument\""), "{text}");
    // Detaching a slot without a template, or naming no known one: refused.
    for bad in [
        serde_json::json!({"op": "slot.interface", "slot": "fx", "detach": true}),
        serde_json::json!({"op": "slot.interface", "slot": "fx", "template": "lib.nothing"}),
    ] {
        assert!(
            apply(HOST, None, &[op(bad.clone())], &ctx()).is_err(),
            "{bad}"
        );
    }
}

const BY_NAME: &str = r#"schema_version = 1

[project]
name = "by-name"
sample_rate = 48000

[instances]
osc = { module = "std.sine_osc" }
fx = { slot = { inputs = { in = "audio" }, outputs = { out = "audio" } }, load = "std.gain" }
out = { module = "std.audio_out" }

[wiring]
connections = [
  { from = "osc.out", to = "fx.in" },
  { from = "fx.out", to = "out.l" },
]
"#;

/// A port matched by name keeps its match when renamed: `map` takes the
/// content's name, so the plan is the same (ADR 0037 test 4); the reply
/// says so. Undone byte for byte.
#[test]
fn renaming_a_port_matched_by_name_keeps_its_match() {
    let before = plan_dump(BY_NAME);
    let (text, patched) = round_trip(
        BY_NAME,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"in": "input", "out": "wet"}}),
        )],
    );
    assert!(
        text.contains("map = { input = \"in\", wet = \"out\" }"),
        "{text}"
    );
    assert_eq!(patched.notes.len(), 2, "{:?}", patched.notes);
    assert_eq!(plan_dump(&text), before);
    // A rename and a direction change in one op: the wires on the old name count.
    let refused = apply(
        BY_NAME,
        None,
        &[op(serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"in": "x"}, "retype": [{"name": "x", "role": "output"}]}))],
        &ctx(),
    )
    .unwrap_err();
    assert_eq!(refused.code, "in-use");
}

/// A port the level's `[exports]` name is not removed (`in-use`, naming them).
#[test]
fn an_exported_slot_port_is_not_removed() {
    let text = BY_NAME.replace(
        "[wiring]",
        "[exports]\noutputs = { main = \"fx.out\" }\n\n[wiring]",
    );
    let refused = apply(
        &text,
        None,
        &[op(serde_json::json!({"op": "slot.interface", "slot": "fx", "remove": ["out"], "removeWires": true}))],
        &ctx(),
    )
    .unwrap_err();
    assert_eq!(refused.code, "in-use");
    assert!(
        refused.message.contains("exports.outputs.main"),
        "{}",
        refused.message
    );
}

/// A rename whose new name another rename of the same op takes or gives
/// is refused (chain them as separate ops); across ops, each op reads the
/// file as the one before left it, so the map follows.
#[test]
fn chained_renames_are_separate_ops() {
    for bad in [
        serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"x": "z", "z": "w"}}),
        serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"x": "y", "y": "x"}}),
    ] {
        let refused = apply(HOST, None, &[op(bad.clone())], &ctx()).unwrap_err();
        assert!(
            refused.message.contains("renamed and renamed to"),
            "{bad}: {}",
            refused.message
        );
    }
    let (text, patched) = round_trip(
        HOST,
        &[
            op(serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"x": "z"}})),
            op(serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"z": "w"}})),
        ],
    );
    assert!(text.contains("map = { w = \"in\", y = \"out\" }"), "{text}");
    assert!(text.contains("to = \"fx.w\""), "{text}");
    assert_eq!(
        patched.renamed,
        [
            ("fx.x".to_owned(), "fx.z".to_owned()),
            ("fx.z".to_owned(), "fx.w".to_owned())
        ]
    );
    plans(&text).unwrap();
}

/// ADR 0041 §8: a renamed or removed interface parameter's
/// `snapshot_exclude` entry follows it; the slot's names are checked
/// against its interface.
#[test]
fn snapshot_exclude_follows_the_interface() {
    let text = HOST.replace(
        r#"outputs = { y = "audio" } }, load = "std.gain", map = { x = "in", y = "out" } }"#,
        r#"outputs = { y = "audio" }, parameters = { volume = {} } }, load = "std.gain", map = { x = "in", y = "out", volume = "db" }, volume = -6, snapshot_exclude = ["volume"] }"#,
    );
    plans(&text).unwrap();
    let (renamed, patched) = round_trip(
        &text,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"volume": "amount"}}),
        )],
    );
    assert!(
        renamed.contains("snapshot_exclude = [\"amount\"]"),
        "{renamed}"
    );
    assert!(renamed.contains("amount = -6"), "{renamed}");
    assert_eq!(
        patched.follow,
        [("fx.volume".to_owned(), Some("fx.amount".to_owned()))]
    );
    plans(&renamed).unwrap();
    let (removed, patched) = round_trip(
        &text,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "remove": ["volume"]}),
        )],
    );
    assert!(!removed.contains("snapshot_exclude"), "{removed}");
    assert_eq!(patched.follow, [("fx.volume".to_owned(), None)]);
    plans(&removed).unwrap();
    let wrong = text.replace(
        r#"snapshot_exclude = ["volume"]"#,
        r#"snapshot_exclude = ["db"]"#,
    );
    let error = plans(&wrong).unwrap_err();
    assert!(
        error.contains("no parameter of the slot's interface"),
        "{error}"
    );
}

const AUTO: &str = r#"schema_version = 1

[project]
name = "auto"
sample_rate = 48000

[instances]
osc = { module = "std.sine_osc" }
fx = { slot = { inputs = { x = {} }, outputs = { y = { auto = true, kind = "audio", unit = "", range = [] } } }, load = "std.gain", map = { x = "in", y = "out" } }
out = { module = "std.audio_out" }

[wiring]
connections = [
  { from = "osc.out", to = "fx.x" },
  { from = "fx.y", to = "out.l" },
]
"#;

/// ADR 0045 (phase 1): today's interface edits keep an auto port auto: a
/// rename writes it as it was (`{}`, or `{ auto = true, … }` with what it
/// pins), a retype pins the fields it gives, and "Detach" writes a
/// template's auto ports as auto; the plan is the same.
#[test]
fn interface_edits_keep_auto_ports_auto() {
    let before = plan_dump(AUTO);
    let (renamed, _) = round_trip(
        AUTO,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "rename": {"x": "a", "y": "b"}}),
        )],
    );
    assert!(
        renamed.contains("inputs = { a = {} }")
            && renamed.contains(r#"b = { auto = true, kind = "audio", unit = "", range = [] }"#),
        "{renamed}"
    );
    assert_eq!(plan_dump(&renamed), before);
    let (retyped, _) = round_trip(
        AUTO,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "retype": [{"name": "x", "group": "g", "kind": "audio"}]}),
        )],
    );
    assert!(
        retyped.contains(r#"x = { auto = true, kind = "audio", group = "g" }"#),
        "{retyped}"
    );
    assert_eq!(plan_dump(&retyped), before);
    // §9: a retype that pins all five fields leaves nothing inferred, so
    // the port is written typed; its undo is byte for byte (`round_trip`).
    let (pinned, _) = round_trip(
        AUTO,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "retype": [{"name": "x", "shape": "signal", "rate": 1, "kind": "audio", "unit": "V", "range": [0, 1]}]}),
        )],
    );
    assert!(
        pinned.contains(r#"inputs = { x = { kind = "audio", unit = "V", range = [0, 1] } }"#),
        "{pinned}"
    );
    assert_eq!(plan_dump(&pinned), before);

    // Detach writes a template's auto ports as auto, its typed ones typed.
    let bus = "schema_version = 1\n[interface]\nname = \"bus\"\n[inputs]\nx = {}\n[outputs]\ny = { group = \"o\" }\n";
    let templates: BTreeMap<String, Interface> = BTreeMap::from([(
        "bus".to_owned(),
        crate::slot::parse_interface(bus, "bus", false).unwrap(),
    )]);
    let context = Context {
        templates: &templates,
        ..ctx()
    };
    let from = AUTO.replace(
        r#"fx = { slot = { inputs = { x = {} }, outputs = { y = { auto = true, kind = "audio", unit = "", range = [] } } }, load = "std.gain", map = { x = "in", y = "out" } }"#,
        r#"fx = { slot = "bus" }"#,
    );
    let detached = apply(
        &from,
        None,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "detach": true}),
        )],
        &context,
    )
    .unwrap();
    assert!(
        detached.text.contains(
            r#"fx = { slot = { inputs = { x = {} }, outputs = { y = { group = "o" } } } }"#
        ),
        "{}",
        detached.text
    );
}

/// ADR 0045 phase 2 (test 6): `add` with `auto` makes an auto port, the
/// fields it gives pinned; `retype` with `unpin` makes fields inferred (a
/// typed port becomes auto, every other field pinned at its effective
/// value, `unit = ""` and `range = []` where it had none); each undone byte
/// for byte (`round_trip`); a field given and unpinned, `auto` on a
/// parameter, `auto = false` and an unknown field are refused.
#[test]
fn add_auto_and_retype_unpin() {
    let (added, _) = round_trip(
        AUTO,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "add": [{"name": "z", "role": "input", "auto": true}, {"name": "e", "role": "input", "auto": true, "shape": "events"}]}),
        )],
    );
    assert!(added.contains("z = {}"), "{added}");
    assert!(
        added.contains(r#"e = { auto = true, shape = "events" }"#),
        "{added}"
    );
    // Unpinning one field of the typed output `y` after pinning it.
    let typed = AUTO.replace(
        r#"y = { auto = true, kind = "audio", unit = "", range = [] }"#,
        r#"y = { shape = "events", rate = 2, kind = "trigger" }"#,
    );
    let (unpinned, _) = round_trip(
        &typed,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "retype": [{"name": "y", "unpin": ["rate"]}]}),
        )],
    );
    assert!(
        unpinned.contains(
            r#"y = { auto = true, shape = "events", kind = "trigger", unit = "", range = [] }"#
        ),
        "{unpinned}"
    );
    // §9's example: unpinning `kind` of an audio port.
    let audio = AUTO.replace(
        r#"y = { auto = true, kind = "audio", unit = "", range = [] }"#,
        r#"y = "audio""#,
    );
    let (kind, _) = round_trip(
        &audio,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "retype": [{"name": "y", "unpin": ["kind"]}]}),
        )],
    );
    assert!(
        kind.contains(r#"y = { auto = true, shape = "signal", rate = 1, unit = "", range = [] }"#),
        "{kind}"
    );
    // An auto port: unpinning a pinned field infers it; all five → `{}`.
    let (all, _) = round_trip(
        AUTO,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "retype": [{"name": "y", "unpin": ["kind", "unit", "range"]}]}),
        )],
    );
    assert!(all.contains("outputs = { y = {} }"), "{all}");
    assert_eq!(plan_dump(&all), plan_dump(AUTO));
    for (entry, said) in [
        (
            serde_json::json!({"retype": [{"name": "y", "kind": "audio", "unpin": ["kind"]}]}),
            "both given and unpinned",
        ),
        (
            serde_json::json!({"retype": [{"name": "y", "unpin": ["colour"]}]}),
            "unknown field",
        ),
        (
            serde_json::json!({"add": [{"name": "p", "role": "parameter", "auto": true}]}),
            "a parameter has no auto type",
        ),
        (
            serde_json::json!({"add": [{"name": "q", "role": "input", "auto": false}]}),
            "true or absent",
        ),
    ] {
        let mut op_json = entry.clone();
        op_json["op"] = serde_json::json!("slot.interface");
        op_json["slot"] = serde_json::json!("fx");
        let error = apply(AUTO, None, &[op(op_json)], &ctx()).unwrap_err();
        assert!(error.to_string().contains(said), "{said}: {error}");
    }
}

/// ADR 0045 §5: a library template may hold no auto port; a project
/// template may.
#[test]
fn only_project_templates_may_hold_auto_ports() {
    let text = "schema_version = 1\n[interface]\nname = \"bus\"\n[inputs]\nx = {}\ny = { auto = true, kind = \"gate\" }\nz = { group = \"g\" }\n";
    let interface = crate::slot::parse_interface(text, "bus", false).unwrap();
    let auto = |name: &str| interface.port(name).unwrap().auto.is_some();
    assert!(auto("x") && auto("y") && !auto("z"), "{interface:?}");
    let problems = crate::slot::parse_interface(text, "bus", true).unwrap_err();
    let messages: Vec<&str> = problems.iter().map(|(_, m)| m.as_str()).collect();
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        messages[0].starts_with("`x` is an auto port; a library interface's ports are typed"),
        "{messages:?}"
    );
}
