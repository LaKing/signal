//! The exports of an own inside, kept in step with the slot.

use super::{
    EMPTY, Files, PAD, VOICE, files, op, plan_dump, project, registry, round_trip, run, sources,
};
use crate::{Project, inside};

/// Export ops on a section-written `[exports.parameters]` and on a file
/// without `[exports]` are undone byte for byte.
#[test]
fn export_ops_round_trip_on_every_form() {
    let start = files(PAD, &[("composites/voice.toml", VOICE)]);
    let (added, _) = round_trip(
        &start,
        "voice",
        &[op(
            serde_json::json!({"op": "export.connect", "role": "parameter", "name": "db", "port": "osc.freq"}),
        )],
    );
    assert!(added["composites/voice.toml"].contains("db = [\"amp.db\", \"osc.freq\"]"));
    round_trip(
        &start,
        "voice",
        &[op(
            serde_json::json!({"op": "export.disconnect", "role": "parameter", "name": "freq", "port": "osc.freq"}),
        )],
    );
    round_trip(
        &start,
        "voice",
        &[op(
            serde_json::json!({"op": "export.connect", "role": "input", "name": "pm", "port": "osc.pm"}),
        )],
    );
    let bare = VOICE.split("\n[exports]").next().unwrap().to_owned() + "\n";
    let start = files(
        &PAD.replace(
            ", load = \"voice\", map = { l = \"out\", r = \"out\", pitch = \"freq\" }, pitch = 330",
            "",
        )
        .replace("other = { module = \"voice\" }\n", "")
        .replace(
            "  { from = \"other.out\", to = \"mix.b\", scale = 0.5 },\n",
            "",
        ),
        &[("composites/voice.toml", &bare)],
    );
    let (wired, _) = round_trip(
        &start,
        "voice",
        &[op(
            serde_json::json!({"op": "export.connect", "role": "output", "name": "out", "port": "amp.out"}),
        )],
    );
    assert!(
        wired["composites/voice.toml"].contains("\n[exports]\noutputs = { out = \"amp.out\" }\n"),
        "{}",
        wired["composites/voice.toml"]
    );
}

fn graph(files: &Files) -> serde_json::Value {
    let project = project(files);
    let planned = project.plan(&registry()).unwrap();
    project.structure(&planned.plan, &registry())
}

fn slot_box<'g>(graph: &'g serde_json::Value, name: &str) -> &'g serde_json::Value {
    graph["top"]["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["name"] == name)
        .unwrap()
}

/// `graph` (additive): each slot box's `slot.inside`; a read-only inside a
/// slot would get (`insides`, by `/slot`), with the slot's interface on its
/// frame; a slot's own inside in `composites` with that frame, `slot` its key.
#[test]
fn graph_gives_each_slot_its_inside() {
    let empty = graph(&files(EMPTY, &[]));
    assert_eq!(
        slot_box(&empty, "fx")["slot"]["inside"],
        serde_json::json!({"level": "/fx", "own": false, "make": "empty", "name": "fx_inside"})
    );
    let inside = &empty["insides"]["/fx"];
    assert_eq!(inside["instances"], serde_json::json!([]));
    assert_eq!(inside["inputs"][0]["name"], "in");
    assert_eq!(inside["inputs"][0]["to"], serde_json::json!([]));
    assert_eq!(inside["inputs"][0]["unmatched"], true);
    assert_eq!(inside["outputs"][0]["name"], "out");
    assert_eq!(inside["slot"], "/fx");

    let shared = files(PAD, &[("composites/voice.toml", VOICE)]);
    let before = graph(&shared);
    assert_eq!(slot_box(&before, "pad")["slot"]["inside"]["make"], "copy");
    let preview = &before["insides"]["/pad"];
    let names = |list: &serde_json::Value| -> Vec<String> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(names(&preview["outputs"]), ["l", "r"]);
    assert_eq!(preview["outputs"][0]["from"], "amp.out");
    // What the copy will be: its exports by the slot's names (no `export`).
    assert!(preview["outputs"][0].get("export").is_none());
    // `db`, which no port of the slot reaches, follows them, marked.
    assert_eq!(names(&preview["parameters"]), ["pitch", "db"]);
    assert_eq!(
        preview["parameters"][0]["to"],
        serde_json::json!(["osc.freq"])
    );
    assert_eq!(preview["parameters"][1]["extra"], true);
    // The shared composite's own level keeps its exports.
    assert_eq!(names(&before["composites"]["voice"]["outputs"]), ["out"]);

    let (own, _) = run(
        &shared,
        "",
        &[op(serde_json::json!({"op": "slot.inside", "slot": "pad"}))],
    )
    .unwrap();
    let after = graph(&own);
    assert_eq!(
        slot_box(&after, "pad")["slot"]["inside"],
        serde_json::json!({"level": "pad_inside", "own": true, "name": "pad_inside"})
    );
    let level = &after["composites"]["pad_inside"];
    assert_eq!(level["slot"], "/pad");
    assert_eq!(names(&level["outputs"]), ["l", "r"]);
    assert!(level["outputs"][0].get("export").is_none());
    assert!(after.get("insides").is_none_or(|i| i.get("/pad").is_none()));

    let gain = EMPTY.replace(
        "fx = { slot = { inputs = { in = \"audio\" }, outputs = { out = \"audio\" } } }",
        "fx = { slot = { inputs = { in = \"audio\" }, outputs = { out = \"audio\" } }, load = \"std.gain\" }",
    );
    let wrapped = graph(&files(&gain, &[]));
    assert_eq!(slot_box(&wrapped, "fx")["slot"]["inside"]["make"], "wrap");
    let inside = &wrapped["insides"]["/fx"];
    assert_eq!(inside["instances"][0]["name"], "gain");
    assert_eq!(inside["inputs"][0]["to"], serde_json::json!(["gain.in"]));
}

/// `[composite] inside_of` is checked for its form only: `<slot>` or
/// `<composite>/<slot>`; another form is an error at the value. A marker
/// naming no slot (an Unload keeps the file) is valid.
#[test]
fn inside_of_is_checked_for_its_form() {
    let composite = |owner: &str| {
        format!(
            "schema_version = 1\n\n[composite]\nname = \"spare\"\ninside_of = \"{owner}\"\n\n[instances]\n"
        )
    };
    for owner in ["fx", "rack/fx", "nobody"] {
        let files = files(EMPTY, &[("composites/spare.toml", &composite(owner))]);
        Project::from_sources(sources(&files)).unwrap_or_else(|d| panic!("{owner}: {d:#?}"));
    }
    for owner in ["/fx", "a/b/c", "Fx", ""] {
        let files = files(EMPTY, &[("composites/spare.toml", &composite(owner))]);
        let errors = Project::from_sources(sources(&files))
            .err()
            .unwrap_or_default();
        assert!(
            errors
                .iter()
                .any(|d| d.message.contains("invalid `inside_of`")
                    && d.file == "composites/spare.toml"),
            "{owner}: {errors:#?}"
        );
    }
}

/// Review follow-up 1: renaming a slot port onto another export of its own
/// inside (`pitch` → `db`, an export no port reaches) is refused, both files
/// unchanged; `rename_export` never overwrites a key.
#[test]
fn a_rename_onto_an_existing_export_is_refused() {
    let start = files(PAD, &[("composites/voice.toml", VOICE)]);
    let (own, _) = run(
        &start,
        "",
        &[op(serde_json::json!({"op": "slot.inside", "slot": "pad"}))],
    )
    .unwrap();
    let refused = run(
        &own,
        "",
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "pad", "rename": {"pitch": "db"}}),
        )],
    )
    .unwrap_err();
    assert_eq!(refused.code, "bad-value");
    assert!(
        refused.message.contains("`db` is an export"),
        "{}",
        refused.message
    );
    let inside = &own["composites/pad_inside.toml"];
    assert!(inside::has_export(inside, "db"));
    assert_eq!(inside::rename_export(inside, "pitch", "db"), None);
    assert_eq!(
        inside::rename_export(inside, "pitch", "l"),
        None,
        "across roles too"
    );
}

/// Review follow-up 2: the read-only preview of a project composite loaded
/// through a `map` is the copy (its frame names are the copy's exports), so
/// the first edits the schematic derives from it (a frame wire disconnected;
/// a module deleted with the frame wires on it) apply to the copy.
#[test]
fn first_edits_from_a_mapped_preview_apply_to_the_copy() {
    let start = files(PAD, &[("composites/voice.toml", VOICE)]);
    let preview = graph(&start)["insides"]["/pad"].clone();
    let (own, _) = run(
        &start,
        "",
        &[op(serde_json::json!({"op": "slot.inside", "slot": "pad"}))],
    )
    .unwrap();
    // A frame wire: export name and port as the preview's frame gives them.
    let l = &preview["outputs"][0];
    let wire = serde_json::json!({"op": "export.disconnect", "role": "output",
        "name": l["export"].as_str().or(l["name"].as_str()), "port": l["from"]});
    let (cut, _) = round_trip(&own, "pad_inside", &[op(wire)]);
    project(&cut).plan(&registry()).unwrap();
    // A module deleted: every frame wire on it first, as `insideOps` writes them.
    let mut ops = Vec::new();
    for (list, role) in [("inputs", "input"), ("parameters", "parameter")] {
        for e in preview[list].as_array().unwrap() {
            for target in e["to"].as_array().unwrap() {
                if target.as_str().unwrap().starts_with("amp.") {
                    ops.push(op(
                        serde_json::json!({"op": "export.disconnect", "role": role,
                        "name": e["export"].as_str().or(e["name"].as_str()), "port": target}),
                    ));
                }
            }
        }
    }
    for e in preview["outputs"].as_array().unwrap() {
        if e["from"].as_str().is_some_and(|f| f.starts_with("amp.")) {
            ops.push(op(
                serde_json::json!({"op": "export.disconnect", "role": "output",
                "name": e["export"].as_str().or(e["name"].as_str()), "port": e["from"]}),
            ));
        }
    }
    assert_eq!(ops.len(), 3, "l, r and db reach amp");
    ops.push(op(
        serde_json::json!({"op": "instance.remove", "name": "amp"}),
    ));
    let (gone, _) = round_trip(&own, "pad_inside", &ops);
    project(&gone).plan(&registry()).unwrap();
}

/// Review follow-up 3: a slot's own inside is loaded by that slot only:
/// another slot loading it, or a plain instance of it, is an error at the
/// reference; the owner loading it is fine.
#[test]
fn an_own_inside_is_its_slots_only() {
    let start = files(PAD, &[("composites/voice.toml", VOICE)]);
    let (own, _) = run(
        &start,
        "",
        &[op(serde_json::json!({"op": "slot.inside", "slot": "pad"}))],
    )
    .unwrap();
    // `modules` says whose it is, so the Load dialog lists it for its slot only.
    let modules = project(&own).modules(&registry());
    let entry = |name: &str| {
        modules["composites"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["module"] == name)
            .cloned()
            .unwrap()
    };
    assert_eq!(entry("pad_inside")["inside_of"], "pad");
    assert!(entry("voice").get("inside_of").is_none());
    for (entry, what) in [
        (
            "thief = { slot = { outputs = { l = \"audio\" } }, load = \"pad_inside\" }\n",
            "set its `inside_of` to `\"thief\"`",
        ),
        (
            "plain = { module = \"pad_inside\" }\n",
            "remove its `inside_of`",
        ),
    ] {
        let mut taken = own.clone();
        let text =
            taken["project.toml"].replace("out = { module", &format!("{entry}out = {{ module"));
        taken.insert("project.toml".to_owned(), text);
        let errors = Project::from_sources(sources(&taken))
            .err()
            .unwrap_or_default();
        assert!(
            errors
                .iter()
                .any(|d| d.message.contains("is the own inside of") && d.message.contains(what)),
            "{entry}: {errors:#?}"
        );
    }
    // Through `slot.load` the edit is refused when the project is loaded.
    let (loaded, _) = run(
        &own,
        "",
        &[op(serde_json::json!({"op": "slot.add", "name": "thief", "slot": {"outputs": {"l": "audio"}}, "load": "pad_inside"}))],
    )
    .unwrap();
    assert!(Project::from_sources(sources(&loaded)).is_err());
}

/// Re-review follow-up: with `map = { l = "r" }` on a slot holding its own
/// inside, removing `l` keeps the export `r` (port `r` still matches it),
/// and renaming `r` renames the export and the `map` value naming it; both
/// plan as before (but for the port removed), undone byte for byte.
#[test]
fn a_map_onto_another_port_s_export_is_kept_in_step() {
    let start = files(PAD, &[("composites/voice.toml", VOICE)]);
    let (own, _) = run(
        &start,
        "",
        &[op(serde_json::json!({"op": "slot.inside", "slot": "pad"}))],
    )
    .unwrap();
    let (mapped, _) = run(
        &own,
        "",
        &[op(
            serde_json::json!({"op": "slot.map", "slot": "pad", "map": {"l": "r"}}),
        )],
    )
    .unwrap();
    let before = plan_dump(&mapped);
    let (removed, _) = round_trip(
        &mapped,
        "",
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "pad", "remove": ["l"], "removeWires": true}),
        )],
    );
    assert!(
        inside::has_export(&removed["composites/pad_inside.toml"], "r"),
        "{}",
        removed["composites/pad_inside.toml"]
    );
    let planned = project(&removed).plan(&registry()).unwrap();
    let pad = planned.slots.iter().find(|s| s.slot == "/pad").unwrap();
    assert_eq!(
        pad.matches
            .iter()
            .find(|m| m.port == "r")
            .unwrap()
            .content
            .as_deref(),
        Some("r"),
        "r still matched"
    );
    let (renamed, _) = round_trip(
        &mapped,
        "",
        &[op(
            serde_json::json!({"op": "slot.interface", "slot": "pad", "rename": {"r": "rr"}}),
        )],
    );
    assert!(inside::has_export(
        &renamed["composites/pad_inside.toml"],
        "rr"
    ));
    assert!(
        renamed["project.toml"].contains("map = { l = \"rr\" }"),
        "{}",
        renamed["project.toml"]
    );
    assert_eq!(plan_dump(&renamed), before);
}

/// Re-review follow-up: a project composite that includes a project (ADR
/// 0035) does not keep slots from opening: the previews are read in the
/// project's folder, an empty slot's and a mapped composite's (whose frame
/// is the copy's names) alike.
#[test]
fn previews_read_beside_a_composite_that_includes_a_project() {
    let root = std::env::temp_dir().join(format!("signal-inside-include-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let host = root.join("host");
    let sub = root.join("sub");
    std::fs::create_dir_all(host.join("composites")).unwrap();
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(
        sub.join("project.toml"),
        "schema_version = 1\n\n[project]\nname = \"sub\"\nsample_rate = 48000\n\n[instances]\nosc = { module = \"std.sine_osc\" }\nout = { module = \"std.audio_out\", gain = 0.1 }\n\n[wiring]\nconnections = [{ from = \"osc.out\", to = \"out.l\" }]\n",
    )
    .unwrap();
    let with_include = VOICE.replace(
        "amp = { module = \"std.gain\", db = -6 }",
        "amp = { module = \"std.gain\", db = -6 }\ninc = { project = \"../sub\" }",
    );
    std::fs::write(host.join("composites/voice.toml"), &with_include).unwrap();
    let text = PAD.replace(
        "out = { module = \"std.audio_out\" }",
        "fx = { slot = { outputs = { y = \"audio\" } } }\nout = { module = \"std.audio_out\" }",
    );
    std::fs::write(host.join("project.toml"), text).unwrap();
    let project = Project::load(&host).unwrap_or_else(|e| panic!("{e}"));
    let planned = project
        .plan(&registry())
        .unwrap_or_else(|d| panic!("{d:#?}"));
    let graph = project.structure(&planned.plan, &registry());
    assert_eq!(
        graph["insides"]["/fx"]["outputs"][0]["name"], "y",
        "the empty slot opens"
    );
    let preview = &graph["insides"]["/pad"];
    assert_eq!(preview["outputs"][0]["name"], "l");
    assert!(
        preview["outputs"][0].get("export").is_none(),
        "the copy's names, not the content's: {preview}"
    );
    assert!(
        preview["instances"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["name"] == "inc")
    );
    let _ = std::fs::remove_dir_all(&root);
}
