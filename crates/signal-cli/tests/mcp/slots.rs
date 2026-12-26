//! The slot tools, and what may be loaded.

use std::fs;

use serde_json::{Value, json};

use super::mcp_common;
use super::mcp_common::Mcp;

// ---------------------------------------------------------------------------
// Slots (ADR 0037 phase 3).

/// The slot tools write the slot's entry as text, as the schematic's
/// menus do: add, interface edits (a rename following the wires), map,
/// unload, load; a project outside the folders this server may load from is
/// refused until `--load-root` names one around it.
#[test]
fn the_slot_tools_add_edit_load_and_unload_a_slot() {
    let text = "schema_version = 1\n\n[project]\nname = \"slots\"\nsample_rate = 48000\n\n[instances]\nosc = { module = \"std.sine_osc\" }\nout = { module = \"std.audio_out\", gain = 0.2 }\n\n[wiring]\nconnections = [\n  { from = \"osc.out\", to = \"out.l\" },\n]\n";
    let dir = mcp_common::project(text, "mcp-slots");
    let beside = dir.parent().unwrap().join("beside");
    std::fs::create_dir_all(&beside).unwrap();
    std::fs::write(
        beside.join("project.toml"),
        "schema_version = 1\n\n[project]\nname = \"beside\"\nsample_rate = 48000\n\n[instances]\nosc = { module = \"std.sine_osc\" }\nout = { module = \"std.audio_out\", gain = 0.1 }\n\n[wiring]\nconnections = [\n  { from = \"osc.out\", to = \"out.l\" },\n  { from = \"osc.out\", to = \"out.r\" },\n]\n",
    )
    .unwrap();
    let mut mcp = Mcp::started(&dir, &[]);
    let added = mcp.ok(
        "slot_add",
        json!({"name": "fx", "slot": {"inputs": {"x": "audio"}, "outputs": {"y": "audio"}}, "load": "std.gain"}),
    );
    assert!(added["inverse"].is_array(), "{added}");
    assert!(
        mcp.file("project.toml").contains(
            "fx = { slot = { inputs = { x = \"audio\" }, outputs = { y = \"audio\" } }, load = \"std.gain\" }"
        )
    );
    mcp.ok(
        "slot_map",
        json!({"slot": "fx", "map": {"x": "in", "y": "out"}}),
    );
    // ADR 0044 §7: the slot's voices written, then removed.
    mcp.ok("slot_voices", json!({"slot": "fx", "voices": 2}));
    assert!(mcp.file("project.toml").contains("voices = 2"));
    mcp.ok("slot_voices", json!({"slot": "fx", "voices": null}));
    assert!(!mcp.file("project.toml").contains("voices"));
    mcp.ok(
        "patch",
        json!({"ops": [{"op": "connection.add", "from": "osc.out", "to": "fx.x"}]}),
    );
    mcp.ok(
        "slot_interface",
        json!({"slot": "fx", "rename": {"x": "input"}}),
    );
    let file = mcp.file("project.toml");
    assert!(
        file.contains("{ from = \"osc.out\", to = \"fx.input\" }"),
        "{file}"
    );
    assert!(file.contains("input = \"in\""), "{file}");
    // ADR 0045 phase 2: an auto port added, a typed one unpinned.
    mcp.ok(
        "slot_interface",
        json!({"slot": "fx", "add": [{"name": "side", "role": "input", "auto": true}], "retype": [{"name": "y", "unpin": ["kind"]}]}),
    );
    let file = mcp.file("project.toml");
    assert!(file.contains("side = {}"), "{file}");
    assert!(
        file.contains(r#"y = { auto = true, shape = "signal", rate = 1, unit = "", range = [] }"#),
        "{file}"
    );
    // Removing a wired port: refused, naming the wire.
    let refusal = mcp.refused("slot_interface", json!({"slot": "fx", "remove": ["input"]}));
    assert!(refusal.contains("osc.out → fx.input"), "{refusal}");
    mcp.ok("slot_unload", json!({"slot": "fx"}));
    assert!(!mcp.file("project.toml").contains("load = \"std.gain\""));
    // The same project named in written text: refused alike, an `op` of the
    // arguments never taken for the tool's own.
    let text = mcp.file("project.toml");
    let base = mcp.ok("read_file", json!({"file": "project.toml"}))["base"].clone();
    for load in ["../beside", "/tmp"] {
        let written = text.replace(
            "fx = { slot",
            &format!("other = {{ project = \"{load}\" }}\nfx = {{ slot"),
        );
        let refusal = mcp.refused(
            "write_file",
            json!({"file": "project.toml", "text": written, "base": base}),
        );
        assert!(
            refusal.contains("--load-root") || refusal.contains("no project folder"),
            "{refusal}"
        );
    }
    let refusal = mcp.refused(
        "slot_unload",
        json!({"slot": "fx", "op": "instance.remove"}),
    );
    assert!(
        refusal.contains("no field `op`"),
        "an `op` argument is refused: {refusal}"
    );
    assert!(mcp.file("project.toml").contains("fx = "));

    // `project = ".."` (the folder around this one) is resolved and refused
    // as any other form; and an instance.add whose untrusted edits write an
    // include is refused by the edited file's own projects, whatever the op.
    let text = mcp.file("project.toml");
    let base = mcp.ok("read_file", json!({"file": "project.toml"}))["base"].clone();
    let written = text.replace("fx = { slot", "other = { project = \"..\" }\nfx = { slot");
    let refusal = mcp.refused(
        "write_file",
        json!({"file": "project.toml", "text": written, "base": base}),
    );
    assert!(refusal.contains("--load-root"), "{refusal}");
    let refusal = mcp.refused(
        "patch",
        json!({"ops": [{"op": "instance.add", "name": "evil", "module": "", "edits": [
            {"edit": "insert", "at": {"item": "instance:osc", "offset": 1}, "text": "evil = { project = \"../beside\" }\n"}
        ]}]}),
    );
    assert!(refusal.contains("--load-root"), "{refusal}");
    assert!(!mcp.file("project.toml").contains("evil"));
    // A project beside this one: outside the project's folder.
    let outside = mcp.refused("slot_load", json!({"slot": "fx", "load": "../beside"}));
    assert!(outside.contains("--load-root"), "{outside}");
    assert!(mcp.finish().success());

    let root = dir.parent().unwrap().to_string_lossy().into_owned();
    let mut mcp = Mcp::started(&dir, &["--load-root", &root]);
    mcp.ok(
        "slot_load",
        json!({"slot": "fx", "load": "../beside", "map": {"y": "l"}}),
    );
    assert!(mcp.file("project.toml").contains("load = \"../beside\""));
    assert!(mcp.finish().success());
}

/// Deferred review item: a slot's project outside the folders this server
/// may load from is refused before anything of it is read, whatever op
/// names it (a slot op's `load`, or a slot written by an op's edits and then
/// edited, which the simulation resolves): the refusal is the same whether
/// the path exists or not, and no port name of it reaches the reply. A link
/// inside the project's folder to a project outside is refused alike.
#[test]
fn a_project_outside_the_load_roots_is_refused_unread() {
    let text = "schema_version = 1\n\n[project]\nname = \"slots\"\nsample_rate = 48000\n\n[instances]\nosc = { module = \"std.sine_osc\" }\nfx = { slot = { inputs = { x = \"audio\" }, outputs = { y = \"audio\" } } }\nout = { module = \"std.audio_out\", gain = 0.2 }\n\n[wiring]\nconnections = [\n  { from = \"osc.out\", to = \"out.l\" },\n]\n";
    let dir = mcp_common::project(text, "mcp-load-leak");
    let secret = dir.parent().unwrap().join("secret");
    let secret_project = "schema_version = 1\n\n[project]\nname = \"secret\"\nsample_rate = 48000\n\n[instances]\nzebra_osc = { module = \"std.sine_osc\" }\nzebra_out = { module = \"std.audio_out\", gain = 0.1 }\n\n[wiring]\nconnections = [\n  { from = \"zebra_osc.out\", to = \"zebra_out.l\" },\n]\n\n[exports]\noutputs = { zebra_port = \"zebra_osc.out\" }\n";
    let mut mcp = Mcp::started(&dir, &[]);
    // Each probe: a slot op's load, and a slot written by an instance.add's
    // edits and renamed in the same patch (its content resolved by the
    // simulation, never seen by the look at the ops' loads).
    let probes = |load: &str| {
        let insert =
            format!("spy = {{ slot = {{ outputs = {{ y = \"audio\" }} }}, load = \"{load}\" }}\n");
        vec![
            (
                "slot_load",
                json!({"slot": "fx", "load": load, "map": {"y": "zebra_port"}}),
            ),
            ("slot_load", json!({"slot": "fx", "load": load})),
            (
                "patch",
                json!({"ops": [
                    {"op": "instance.add", "name": "spy", "module": "", "edits": [
                        {"edit": "insert", "at": {"item": "instance:osc", "offset": 1}, "text": insert}
                    ]},
                    {"op": "slot.interface", "slot": "spy", "rename": {"y": "zebra_port"}}
                ]}),
            ),
            (
                "patch",
                json!({"ops": [
                    {"op": "instance.add", "name": "inc", "module": "", "edits": [
                        {"edit": "insert", "at": {"item": "instance:osc", "offset": 1},
                         "text": format!("inc = {{ project = \"{load}\" }}\n")}
                    ]},
                    {"op": "slot.group", "instance": "inc"}
                ]}),
            ),
        ]
    };
    let ask = |mcp: &mut Mcp, load: &str| -> Vec<Value> {
        probes(load)
            .into_iter()
            .map(|(tool, arguments)| {
                let result = mcp.call(tool, arguments);
                assert_eq!(result["isError"], true, "{tool}: {result}");
                result
            })
            .collect()
    };
    let unread = |results: &[Value]| {
        for result in results {
            let text = result.to_string();
            assert!(text.contains("--load-root"), "{text}");
            assert!(
                !text.contains("zebra_osc") && !text.contains("zebra_out"),
                "{text}"
            );
        }
    };
    let missing = ask(&mut mcp, "../secret");
    fs::create_dir_all(&secret).unwrap();
    fs::write(secret.join("project.toml"), secret_project).unwrap();
    let existing = ask(&mut mcp, "../secret");
    assert_eq!(
        missing, existing,
        "the same refusal, whether it exists or not"
    );
    unread(&existing);
    // A link inside the project's folder to the project outside: resolved,
    // refused as the path itself.
    std::os::unix::fs::symlink(&secret, dir.join("link")).unwrap();
    unread(&ask(&mut mcp, "./link"));
    let file = mcp.file("project.toml");
    assert!(
        !file.contains("secret")
            && !file.contains("link")
            && !file.contains("spy")
            && !file.contains("inc "),
        "{file}"
    );
    assert!(mcp.finish().success());
}

/// External review (Codex): the patch simulation reads a panel file
/// (`ui/…`) only when it is the project's own. A `ui/` folder or panel file
/// reached through a link (to a file outside the project) is refused before
/// it is read: the refusal is the same whether the outside file holds what
/// the op names or not, so no op can tell what it holds; the outside file
/// is never written.
#[test]
fn a_panel_file_outside_the_project_is_refused_unread() {
    let text = "schema_version = 1\n\n[project]\nname = \"panels\"\nsample_rate = 48000\n\n[instances]\nosc = { module = \"std.sine_osc\" }\nout = { module = \"std.audio_out\", gain = 0.2 }\n\n[wiring]\nconnections = [\n  { from = \"osc.out\", to = \"out.l\" },\n]\n";
    let dir = mcp_common::project(text, "mcp-ui-leak");
    let outside = dir.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let secret = "<signal-panel><p>zebra secret</p></signal-panel>\n";
    fs::write(outside.join("main.html"), secret).unwrap();
    let mut mcp = Mcp::started(&dir, &[]);
    // `was` is what the op says the file holds now: a guess at the outside
    // file's text, right or wrong.
    let probe = |was: &str| {
        json!({"ops": [{"op": "panel.restore", "file": "main.html",
            "text": "<signal-panel></signal-panel>\n", "was": was}]})
    };
    let ask = |mcp: &mut Mcp| -> (Value, Value) {
        let right = mcp.call("patch", probe(secret));
        let wrong = mcp.call("patch", probe("<p>a guess</p>\n"));
        assert_eq!(right["isError"], true, "{right}");
        (right, wrong)
    };
    // The panel file a link out of the project.
    fs::create_dir_all(dir.join("ui")).unwrap();
    std::os::unix::fs::symlink(outside.join("main.html"), dir.join("ui/main.html")).unwrap();
    let (right, wrong) = ask(&mut mcp);
    assert_eq!(right, wrong, "the same refusal, whatever the file holds");
    assert!(
        right.to_string().contains("not the project's own"),
        "{right}"
    );
    // A hard link to the outside file (second review, ADR 0048): another
    // name of a file that may lie outside the project, refused alike.
    fs::remove_file(dir.join("ui/main.html")).unwrap();
    fs::hard_link(outside.join("main.html"), dir.join("ui/main.html")).unwrap();
    let (right, wrong) = ask(&mut mcp);
    assert_eq!(right, wrong, "the same refusal, whatever the file holds");
    assert!(
        right.to_string().contains("not the project's own"),
        "{right}"
    );
    // `ui/` itself a link out of the project.
    fs::remove_dir_all(dir.join("ui")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("ui")).unwrap();
    let (right, wrong) = ask(&mut mcp);
    assert_eq!(right, wrong, "the same refusal, whatever the file holds");
    assert!(
        right.to_string().contains("not the project's own"),
        "{right}"
    );
    assert_eq!(
        fs::read_to_string(outside.join("main.html")).unwrap(),
        secret
    );
    assert!(mcp.finish().success());
}

/// ADR 0037, editable insides: `slot_inside` makes the slot's own inside
/// (composites/<slot>_inside.toml, the slot loading it); `patch` at its
/// level builds it and wires its frame (`export.connect`); a project in a
/// slot is not copied.
#[test]
fn slot_inside_makes_an_own_inside_built_with_patch() {
    let text = "schema_version = 1\n\n[project]\nname = \"insides\"\nsample_rate = 48000\n\n[instances]\nosc = { module = \"std.sine_osc\" }\nfx = { slot = { inputs = { x = \"audio\" }, outputs = { y = \"audio\" } } }\nout = { module = \"std.audio_out\", gain = 0.2 }\n\n[wiring]\nconnections = [\n  { from = \"osc.out\", to = \"fx.x\" },\n  { from = \"fx.y\", to = \"out.l\" },\n]\n";
    let dir = mcp_common::project(text, "mcp-insides");
    let mut mcp = Mcp::started(&dir, &[]);
    let made = mcp.ok("slot_inside", json!({"slot": "fx"}));
    assert_eq!(made["files"][0]["level"], "fx_inside", "{made}");
    assert!(
        mcp.file("project.toml")
            .contains("fx = { slot = { inputs = { x = \"audio\" }, outputs = { y = \"audio\" } }, load = \"fx_inside\" }")
    );
    assert!(
        mcp.file("composites/fx_inside.toml")
            .contains("inside_of = \"fx\"")
    );
    mcp.ok(
        "patch",
        json!({"level": "fx_inside", "ops": [
            {"op": "instance.add", "name": "amp", "module": "std.gain"},
            {"op": "export.connect", "role": "input", "name": "x", "port": "amp.in"},
            {"op": "export.connect", "role": "output", "name": "y", "port": "amp.out"}
        ]}),
    );
    let inside = mcp.file("composites/fx_inside.toml");
    assert!(
        inside.contains("inputs = { x = \"amp.in\" }")
            && inside.contains("outputs = { y = \"amp.out\" }"),
        "{inside}"
    );
    let refusal = mcp.refused("slot_inside", json!({"slot": "fx"}));
    assert!(refusal.contains("own inside already"), "{refusal}");
    assert!(mcp.finish().success());
}

/// ADR 0046: `slot_group` groups an instance into a slot holding it, its
/// panel's controls on it moved into the slot's part; `patch` with the
/// reply's inverse undoes every file.
#[test]
fn slot_group_moves_the_controls_into_a_part_and_is_undone() {
    let text = "schema_version = 1\n\n[project]\nname = \"group\"\nsample_rate = 48000\n\n[instances]\nosc = { module = \"std.sine_osc\", freq = 220 }\nout = { module = \"std.audio_out\", gain = 0.2 }\n\n[wiring]\nconnections = [\n  { from = \"osc.out\", to = \"out.l\" },\n]\n";
    let dir = mcp_common::project(text, "mcp-group");
    let panel = "<!doctype html>\n<signal-panel>\n  <div class=\"signal-cards\">\n    <section class=\"signal-card\">\n      <h2>osc</h2>\n      <signal-knob bind=\"/osc.freq\" label=\"freq\"></signal-knob>\n    </section>\n  </div>\n</signal-panel>\n";
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    std::fs::write(dir.join("ui/main.html"), panel).unwrap();
    let mut mcp = Mcp::started(&dir, &[]);
    let grouped = mcp.ok("slot_group", json!({"instance": "osc"}));
    assert!(
        mcp.file("project.toml").contains(
            "osc = { slot = { outputs = { out = {} }, parameters = { freq = {} } }, load = \"std.sine_osc\", freq = 220 }"
        ),
        "{grouped}"
    );
    let part = std::fs::read_to_string(dir.join("ui/parts/osc.html")).unwrap();
    assert!(part.contains("bind=\".freq\""), "{part}");
    assert!(
        mcp.file("ui/main.html")
            .contains("<signal-slot bind=\"/osc\">")
    );
    mcp.ok("patch", json!({"ops": grouped["inverse"]}));
    assert_eq!(mcp.file("project.toml"), text);
    assert_eq!(mcp.file("ui/main.html"), panel);
    assert!(!dir.join("ui/parts/osc.html").exists());
    // ADR 0046 §8 (phase 2): `slot_ungroup` is the reverse, as an edit of its own.
    mcp.ok("slot_group", json!({"instance": "osc"}));
    mcp.ok("slot_ungroup", json!({"slot": "osc"}));
    assert_eq!(mcp.file("project.toml"), text);
    assert_eq!(mcp.file("ui/main.html"), panel);
    assert!(!dir.join("ui/parts/osc.html").exists());
    assert!(mcp.finish().success());
}

/// ADR 0051 §5: `slot_make` moves two instances into a new slot's own
/// inside, their panel controls into its part (binds unchanged), and the
/// reply's inverse undoes every file.
#[test]
fn slot_make_makes_an_instrument_and_is_undone() {
    let text = "schema_version = 1\n\n[project]\nname = \"make\"\nsample_rate = 48000\n\n[instances]\nosc = { module = \"std.sine_osc\", freq = 220 }\namp = { module = \"std.gain\", db = -6 }\nout = { module = \"std.audio_out\", gain = 0.2 }\n\n[wiring]\nconnections = [\n  { from = \"osc.out\", to = \"amp.in\" },\n  { from = \"amp.out\", to = \"out.l\" },\n]\n";
    let dir = mcp_common::project(text, "mcp-make");
    let panel = "<!doctype html>\n<signal-panel>\n  <div class=\"signal-cards\">\n    <section class=\"signal-card\">\n      <h2>voice</h2>\n      <signal-knob bind=\"/osc.freq\" label=\"freq\"></signal-knob>\n      <signal-knob bind=\"/amp.db\" label=\"level\"></signal-knob>\n    </section>\n  </div>\n</signal-panel>\n";
    std::fs::create_dir_all(dir.join("ui")).unwrap();
    std::fs::write(dir.join("ui/main.html"), panel).unwrap();
    let mut mcp = Mcp::started(&dir, &[]);
    let made = mcp.ok(
        "slot_make",
        json!({"slot": "voice", "instances": ["osc", "amp"]}),
    );
    let project = mcp.file("project.toml");
    assert!(
        project.contains("voice = { slot = { outputs = { amp_out = {} }, parameters = { osc_freq = {}, amp_db = {} } }, load = \"voice_inside\", seed = \"run\" }"),
        "{project}"
    );
    assert!(
        project.contains("{ from = \"voice.amp_out\", to = \"out.l\" }"),
        "{project}"
    );
    let inside = mcp.file("composites/voice_inside.toml");
    assert!(
        inside.contains("{ from = \"osc.out\", to = \"amp.in\" }"),
        "{inside}"
    );
    let part = std::fs::read_to_string(dir.join("ui/parts/voice.html")).unwrap();
    // Bound on the slot's own ports: a parameter inside a composite is no control.
    assert!(
        part.contains("bind=\".osc_freq\"") && part.contains("bind=\".amp_db\""),
        "{part}"
    );
    assert!(
        mcp.file("ui/main.html")
            .contains("<signal-slot bind=\"/voice\">")
    );
    mcp.ok("patch", json!({"ops": made["inverse"]}));
    assert_eq!(mcp.file("project.toml"), text);
    assert_eq!(mcp.file("ui/main.html"), panel);
    assert!(!dir.join("ui/parts/voice.html").exists());
    assert!(!dir.join("composites/voice_inside.toml").exists());
    assert!(mcp.finish().success());
}

/// ADR 0051 §5, test 7: Make instrument on the studio's drum machine (its
/// step sequencer with its pattern and tick events, the seven 909 voices
/// and their two mixers, hats and cymbal drawing noise)
/// renders the studio's audio bit for bit; only addresses and the log move.
#[test]
fn make_instrument_on_the_studio_keeps_its_audio() {
    let render = |dir: &std::path::Path, out: &str| -> serde_json::Value {
        let out = dir.join(out);
        let status = std::process::Command::new(env!("CARGO_BIN_EXE_signal"))
            .args([
                "render",
                dir.to_str().unwrap(),
                "--seconds",
                "4",
                "--out",
                out.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(status.status.success(), "{status:?}");
        serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap()
    };
    let dir = mcp_common::copy_of("studio", "mcp-make-studio");
    let before = render(&dir, "before");
    let mut mcp = Mcp::started(&dir, &[]);
    let drums = [
        "drums", "kick", "snare", "clap", "hats", "tom", "rim", "cymbal", "drum_a", "drum_b",
    ];
    mcp.ok("slot_make", json!({"slot": "rhythm", "instances": drums}));
    assert!(mcp.finish().success());
    let project = std::fs::read_to_string(dir.join("project.toml")).unwrap();
    assert!(project.contains("rhythm = { slot = {"), "{project}");
    let after = render(&dir, "after");
    assert_eq!(after["audio_fnv1a64"], before["audio_fnv1a64"]);
    // The drums' controls moved into the part, and every binding checks.
    let part = std::fs::read_to_string(dir.join("ui/parts/rhythm.html")).unwrap();
    assert!(part.contains("bind=\".kick_tune\""), "{part}");
    let check = std::process::Command::new(env!("CARGO_BIN_EXE_signal"))
        .args(["ui", "check", dir.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{}{}",
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
}

/// ADR 0051 §10, test 8: an instrument travels. The studio's drum machine
/// made an instrument, saved as a project (`signal slot-export`), linked
/// back (`load = "<path>"`), then copied in as the slot's own inside
/// (`signal vendor --slot`): the studio's audio bit for bit at each step,
/// and its panels check.
#[test]
fn an_instrument_saved_linked_and_copied_back_keeps_the_studio_s_audio() {
    let signal = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_signal"))
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };
    let hash = |dir: &std::path::Path, name: &str| -> serde_json::Value {
        let out = dir.join(name);
        signal(&[
            "render",
            dir.to_str().unwrap(),
            "--seconds",
            "4",
            "--out",
            out.to_str().unwrap(),
        ]);
        let manifest: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap())
                .unwrap();
        manifest["audio_fnv1a64"].clone()
    };
    let dir = mcp_common::copy_of("studio", "mcp-travel");
    let original = hash(&dir, "r0");
    let mut mcp = Mcp::started(&dir, &[]);
    let drums = [
        "drums", "kick", "snare", "clap", "hats", "tom", "rim", "cymbal", "drum_a", "drum_b",
    ];
    mcp.ok("slot_make", json!({"slot": "rhythm", "instances": drums}));
    assert!(mcp.finish().success());
    assert_eq!(hash(&dir, "r1"), original, "made");
    // Saved as a project of its own beside the studio.
    let saved = dir.parent().unwrap().join("rhythm-saved");
    let _ = std::fs::remove_dir_all(&saved);
    signal(&[
        "slot-export",
        dir.to_str().unwrap(),
        "rhythm",
        "--out",
        saved.to_str().unwrap(),
    ]);
    let panel = std::fs::read_to_string(saved.join("ui/main.html")).unwrap();
    assert!(
        panel.contains("bind=\"/kick.tune\"") && !panel.contains("part="),
        "{panel}"
    );
    // Linked: the slot loads the saved project.
    let text = std::fs::read_to_string(dir.join("project.toml")).unwrap();
    let linked = text.replace(
        "load = \"rhythm_inside\", seed = \"run\"",
        "load = \"../rhythm-saved\"",
    );
    assert_ne!(linked, text);
    std::fs::write(dir.join("project.toml"), &linked).unwrap();
    assert_eq!(hash(&dir, "r2"), original, "linked");
    // Copied in: its own inside again, with the project's seed.
    signal(&["vendor", dir.to_str().unwrap(), "--slot", "rhythm"]);
    let copied = std::fs::read_to_string(dir.join("project.toml")).unwrap();
    assert!(copied.contains("load = \"rhythm_inside_2\""), "{copied}");
    assert_eq!(hash(&dir, "r3"), original, "copied");
    signal(&["ui", "check", dir.to_str().unwrap()]);
}

/// ADR 0044 §6–7, test 10: a poly slot's allocator is structure: its
/// `voices` is no control and `set_parameter` refuses it; `slot_voices`
/// changes the count in the file, applied live.
#[test]
fn a_poly_slot_s_voices_are_written_not_set() {
    let dir = mcp_common::copy_of("studio-poly", "mcp-poly");
    let mut mcp = Mcp::started(&dir, &[]);
    let info = mcp.ok("project_info", json!({}));
    assert!(!info.to_string().contains("/pad/alloc"), "{info}");
    let refused = mcp.refused(
        "set_parameter",
        json!({"address": "/pad/alloc.voices", "value": 2}),
    );
    assert!(
        refused.contains("set by writing the slot's `voices`"),
        "{refused}"
    );
    mcp.ok("slot_voices", json!({"slot": "pad", "voices": 4}));
    assert!(mcp.file("project.toml").contains("voices = 4"));
    assert!(mcp.finish().success());
}
