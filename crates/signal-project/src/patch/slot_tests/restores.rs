//! What an edit removed, put back.

use super::{HOST, ctx, op, plans, round_trip};
use crate::patch::*;

const SECTIONS: &str = r#"schema_version = 1

[project]
name = "sections"
sample_rate = 48000

[instances]
osc = { module = "std.sine_osc" }
out = { module = "std.audio_out" }

# The bus, as a table.
[instances.bus]
load = "std.gain"
map = { x = "in" }

[instances.bus.slot]
inputs = { x = "audio" }  # what comes in
outputs = { out = "audio" }

[wiring]
connections = [
  { from = "osc.out", to = "bus.x" },
  { from = "bus.out", to = "out.l" },
]
"#;

#[test]
fn a_slot_written_as_sections_is_edited_in_place_with_its_comments() {
    plans(SECTIONS).unwrap();
    let (text, _) = round_trip(
        SECTIONS,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "bus",
            "add": [{"name": "side", "role": "input", "kind": "audio"}]}),
        )],
    );
    assert!(
        text.contains("inputs = { x = \"audio\", side = \"audio\" }  # what comes in"),
        "{text}"
    );
    assert!(text.contains("# The bus, as a table."), "{text}");
    plans(&text).unwrap();
    let (text, _) = round_trip(
        SECTIONS,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "bus", "rename": {"x": "input"}}),
        )],
    );
    assert!(
        text.contains("{ from = \"osc.out\", to = \"bus.input\" }"),
        "{text}"
    );
    plans(&text).unwrap();
    let (text, _) = round_trip(
        SECTIONS,
        &[op(
            serde_json::json!({"op": "slot.load", "slot": "bus", "load": "std.mix", "map": {"x": "a"}}),
        )],
    );
    assert!(
        text.contains("load = \"std.mix\"\nmap = { x = \"a\" }\n"),
        "{text}"
    );
    plans(&text).unwrap();
}

#[test]
fn an_untrusted_restore_writes_only_the_slots_own_keys() {
    for bad in [
        serde_json::json!({"op": "slot.restore", "slot": "fx", "changes": [{"path": ["module"], "value": "\"std.mix\""}]}),
        serde_json::json!({"op": "slot.restore", "slot": "fx", "changes": [{"path": ["gpu"], "value": "\"metal\""}]}),
        serde_json::json!({"op": "slot.restore", "slot": "osc", "changes": [{"path": ["load"], "value": "\"std.mix\""}]}),
        serde_json::json!({"op": "slot.restore", "slot": "fx", "changes": [{"path": ["load"], "value": "not toml ="}]}),
        serde_json::json!({"op": "slot.restore", "slot": "fx", "changes": [{"path": ["slot"]}]}),
        serde_json::json!({"op": "slot.restore", "slot": "fx", "wires": {"x": "Bad"}}),
    ] {
        assert!(
            apply(HOST, None, &[op(bad.clone())], &ctx()).is_err(),
            "{bad}"
        );
    }
    // A restore of its own keys is a plain edit.
    let patched = apply(
        HOST,
        None,
        &[op(serde_json::json!({"op": "slot.restore", "slot": "fx", "changes": [{"path": ["load"], "value": "\"std.mix\""}]}))],
        &ctx(),
    )
    .unwrap();
    assert!(patched.text.contains("load = \"std.mix\""));
}

#[test]
fn a_removed_slot_is_put_back_by_the_instance_undo() {
    let patched = apply(
        HOST,
        None,
        &[op(
            serde_json::json!({"op": "instance.remove", "name": "fx"}),
        )],
        &ctx(),
    )
    .unwrap();
    assert!(!patched.text.contains("fx"));
    let undone = apply(&patched.text, None, &patched.inverse, &ctx()).unwrap();
    assert_eq!(undone.text, HOST);
    let redone = apply(&undone.text, None, &undone.inverse, &ctx()).unwrap();
    assert_eq!(redone.text, patched.text);
}

const COMMENTED: &str = r#"schema_version = 1

[project]
name = "commented"
sample_rate = 48000

[instances]
osc = { module = "std.sine_osc" }
out = { module = "std.audio_out" }

[instances.bus]
# what it plays
load = "std.gain"  # for now
# how it maps
map = { x = "in" }
seed_note = 1

[instances.bus.slot]
inputs = { x = "audio" }
outputs = { out = "audio" }

[wiring]
connections = [
  { from = "osc.out", to = "bus.x" },
]
"#;

/// A key removed from a section takes its comment lines and trailing
/// comment with it, and its undo puts them back byte for byte.
#[test]
fn a_removed_key_s_comments_come_back_with_its_undo() {
    let text = COMMENTED.replace("seed_note = 1\n", "");
    plans(&text).unwrap();
    let (unloaded, _) = round_trip(
        &text,
        &[op(serde_json::json!({"op": "slot.unload", "slot": "bus"}))],
    );
    assert!(
        !unloaded.contains("what it plays") && !unloaded.contains("for now"),
        "{unloaded}"
    );
    assert!(
        unloaded.contains("# how it maps\nmap = { x = \"in\" }"),
        "{unloaded}"
    );
    let (unmapped, _) = round_trip(
        &text,
        &[op(
            serde_json::json!({"op": "slot.map", "slot": "bus", "map": {}}),
        )],
    );
    assert!(
        unmapped.contains("load = \"std.gain\"  # for now\n\n[instances.bus.slot]"),
        "{unmapped}"
    );
}

/// A restore that makes the tables it writes into removes them again on
/// its undo: no empty table is left.
#[test]
fn a_restore_s_undo_removes_the_tables_it_made() {
    let text = HOST.replace(r#", map = { x = "in", y = "out" }"#, "");
    assert!(!text.contains("map ="));
    let (written, _) = round_trip(
        &text,
        &[op(
            serde_json::json!({"op": "slot.restore", "slot": "fx", "changes": [
                {"path": ["map", "x"], "value": "\"in\""},
                {"path": ["slot", "parameters", "gain"], "value": "{}"},
            ]}),
        )],
    );
    assert!(written.contains("map = { x = \"in\" }"), "{written}");
    // The round trip checked the undo byte for byte: no `map = {}` stays.
}

/// An untrusted restore's `decor` is spacing and comments only: one that
/// would write a table, a key or a line break after a value is refused,
/// nothing written; a comment line is taken.
#[test]
fn an_untrusted_decor_writes_only_spacing_and_comments() {
    let text = COMMENTED.replace("seed_note = 1\n", "");
    let restore = |decor: serde_json::Value| {
        op(
            serde_json::json!({"op": "slot.restore", "slot": "bus", "changes": [
                {"path": ["seed"], "value": "3", "decor": decor}
            ]}),
        )
    };
    for evil in [
        serde_json::json!([
            "\n\n[instances.evil]\nproject = \"/outside\"\n",
            " ",
            " ",
            ""
        ]),
        serde_json::json!(["", " ", " ", " # ok\nproject = \"/outside\""]),
        serde_json::json!(["", " = 1\nmodule = \"x\"\nk", " ", ""]),
        serde_json::json!(["", " ", " \"/x\" #", ""]),
        serde_json::json!(["# fine", " "]),
    ] {
        let refused = apply(&text, None, &[restore(evil.clone())], &ctx()).unwrap_err();
        assert_eq!(refused.code, "bad-value", "{evil}");
    }
    let patched = apply(
        &text,
        None,
        &[restore(serde_json::json!([
            "# a seed\n",
            " ",
            " ",
            "  # its own"
        ]))],
        &ctx(),
    )
    .unwrap();
    assert!(
        patched.text.contains("# a seed\nseed = 3  # its own\n"),
        "{}",
        patched.text
    );
}

/// A rename onto a name the same op removes: the removal comes first, so
/// the renamed parameter keeps its `snapshot_exclude` entry, and the
/// follow list says so in order.
#[test]
fn a_rename_onto_a_removed_name_keeps_its_snapshot_state() {
    let text = HOST.replace(
        r#"outputs = { y = "audio" } }, load = "std.gain", map = { x = "in", y = "out" } }"#,
        r#"outputs = { y = "audio" }, parameters = { volume = {}, level = {} } }, load = "std.gain", map = { x = "in", y = "out", level = "db" }, snapshot_exclude = ["level", "volume"] }"#,
    );
    plans(&text).unwrap();
    let (edited, patched) = round_trip(
        &text,
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "fx", "remove": ["volume"], "rename": {"level": "volume"}}),
        )],
    );
    assert!(
        edited.contains(r#"snapshot_exclude = ["volume"]"#),
        "{edited}"
    );
    assert_eq!(
        patched.follow,
        [
            ("fx.volume".to_owned(), None),
            ("fx.level".to_owned(), Some("fx.volume".to_owned()))
        ]
    );
    plans(&edited).unwrap();
}

/// External review, finding 2: a slot op's undo names the values it
/// replaces (`was`). Loaded here, unloaded or replaced there since: the
/// undo is refused as `changed`, nothing written. Across an unrelated edit
/// (a wire scaled) it undoes and redoes.
#[test]
fn a_slot_undo_over_a_newer_edit_of_its_keys_is_refused() {
    let load = |what: &str| op(serde_json::json!({"op": "slot.load", "slot": "fx", "load": what}));
    let mine = apply(HOST, None, &[load("std.mix")], &ctx()).unwrap();
    let json = serde_json::to_string(&mine.inverse).unwrap();
    assert!(json.contains("\"was\":"), "{json}");
    let inverse: Vec<Op> = serde_json::from_str(&json).unwrap();
    for theirs in [
        op(serde_json::json!({"op": "slot.unload", "slot": "fx"})),
        load("std.gain"),
    ] {
        let theirs = apply(&mine.text, None, &[theirs], &ctx()).unwrap();
        let error = apply(&theirs.text, None, &inverse, &ctx()).unwrap_err();
        assert_eq!(error.code, "changed", "{error}");
        assert!(error.message.contains("`load`"), "{error}");
    }
    let wire = op(
        serde_json::json!({"op": "connection.scale", "from": "fx.y", "to": "out.r", "scale": 0.5}),
    );
    let unrelated = apply(&mine.text, None, std::slice::from_ref(&wire), &ctx()).unwrap();
    let undone = apply(&unrelated.text, None, &inverse, &ctx()).unwrap();
    assert_eq!(
        undone.text,
        apply(HOST, None, &[wire], &ctx()).unwrap().text
    );
    let redone = apply(&undone.text, None, &undone.inverse, &ctx()).unwrap();
    assert_eq!(redone.text, unrelated.text);
}

#[test]
fn an_instance_written_as_sections_is_removed_whole_and_comes_back() {
    let (text, _) = round_trip(
        SECTIONS,
        &[
            op(serde_json::json!({"op": "connection.remove", "from": "osc.out", "to": "bus.x"})),
            op(serde_json::json!({"op": "connection.remove", "from": "bus.out", "to": "out.l"})),
            op(serde_json::json!({"op": "instance.remove", "name": "bus"})),
        ],
    );
    assert!(!text.contains("[instances.bus"), "{text}");
    assert!(
        !text.contains("inputs = "),
        "its body stayed behind: {text}"
    );
    assert!(text.contains("[wiring]"), "{text}");
    plans(&text).unwrap();
}

#[test]
fn an_instance_of_dotted_keys_two_deep_is_removed_whole() {
    let text = "schema_version = 1\n[project]\nname = \"d\"\nsample_rate = 48000\n\
                [instances]\nosc.module = \"std.sine_osc\"\nosc.set.freq = 220\nosc.set.level = 0.5\n\
                out = { module = \"std.audio_out\" }\n";
    let (cut, _) = round_trip(
        text,
        &[op(
            serde_json::json!({"op": "instance.remove", "name": "osc"}),
        )],
    );
    assert!(!cut.contains("osc"), "{cut}");
}

#[test]
fn an_instance_whose_sections_stand_apart_is_not_cut_with_what_is_between() {
    let apart = "schema_version = 1\n[project]\nname = \"a\"\nsample_rate = 48000\n\
                 [instances.bus]\nload = \"std.gain\"\nmap = { x = \"in\" }\n\
                 [instances.out]\nmodule = \"std.audio_out\"\n\
                 [instances.bus.slot]\ninputs = { x = \"audio\" }\noutputs = { out = \"audio\" }\n";
    let error = apply(
        apart,
        None,
        &[op(
            serde_json::json!({"op": "instance.remove", "name": "bus"}),
        )],
        &ctx(),
    )
    .err()
    .map(|e| e.to_string())
    .unwrap_or_default();
    assert!(error.contains("stand apart"), "{error}");
}
