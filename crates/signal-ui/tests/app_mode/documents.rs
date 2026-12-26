//! A `.signal` project opened, edited and marked as edited.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use signal_project::archive;
use signal_ui::setup::Setup;

use super::common::{Rig, Transport};
use super::{app_rig, commit, common, gain_in, gain_of, packed};

/// M2.8-12 AC13, AC15-AC18: a .signal file opens into a working folder
/// under the Open folder, the Setup records the file, a commit makes it
/// edited and Save writes it back; opening another project while edited is
/// refused until the edits are let go, which removes the working folder.
fn a_signal_file_opens_in_a_working_folder(transport: Transport) {
    let mut rig = app_rig("signal-open", transport, None);
    let file = packed(&rig, "tone");
    let open_root = rig.setup.with_file_name("Open");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    assert_eq!(opened["loads"], true, "{opened}");
    assert_eq!(opened["file"], file.display().to_string());
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    assert!(working.starts_with(&open_root), "{}", working.display());
    assert!(working.join("project.toml").is_file());
    assert_eq!(Setup::load(&rig.setup).0.last_project, Some(file.clone()));
    let app = rig.request(&mut ws, 2, json!({"type": "app.get"}), "app");
    assert_eq!(app["project"]["file"], file.display().to_string());
    assert_eq!(app["project"]["name"], "tone");
    assert_eq!(app["project"]["edited"], false);
    assert_eq!(app["project"]["sampleRate"], 48_000);

    // A live edit is written to the working folder: the project is edited.
    commit(&mut rig, &mut ws, 3, 0.25);
    assert!(gain_in(&working).contains("gain = 0.25"));
    let status = rig.host().project_status().unwrap();
    assert!(status.edited);
    assert_eq!(status.file.as_deref(), Some(file.as_path()));
    let edited = rig.wait(&mut ws, "edited", |got| {
        got.of("app")
            .filter(|a| a["project"]["edited"] == true)
            .cloned()
    });
    assert_eq!(edited["project"]["name"], "tone");
    assert!(gain_of(&file).contains("gain = 0.5"), "not saved yet");

    // Save writes the archive back and clears edited.
    let saved = rig.request(&mut ws, 4, json!({"type": "project.save"}), "saved");
    assert_eq!(saved["file"], file.display().to_string());
    assert!(gain_of(&file).contains("gain = 0.25"));
    assert!(!rig.host().project_status().unwrap().edited);
    let leftovers: Vec<_> = fs::read_dir(file.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "the write is atomic, no temporary left"
    );

    // Edited again: another project is not opened until asked.
    commit(&mut rig, &mut ws, 5, 0.125);
    let folder = rig.dir.display().to_string();
    let refused = rig.request(
        &mut ws,
        6,
        json!({"type": "project.open", "path": folder}),
        "error",
    );
    assert_eq!(refused["code"], "edited");
    assert_eq!(refused["message"], "Save changes to tone?");
    assert!(working.is_dir(), "nothing was let go");
    let opened = rig.request(
        &mut ws,
        7,
        json!({"type": "project.open", "path": folder, "unsaved": "discard"}),
        "project",
    );
    assert_eq!(opened["file"], Value::Null);
    assert!(
        !working.exists(),
        "the working folder goes with its project"
    );
    assert!(
        gain_of(&file).contains("gain = 0.25"),
        "Don't Save left the file"
    );
    rig.finish();
}

/// ADR 0042, 0043 (the operator's decision after the review of c89253a): a
/// `.signal` file whose only difference from what plays is values corrected
/// on load opens neither edited nor revertible (no prompt on open, quit or
/// Revert to Saved, which would only loop), shows the corrections in its
/// warnings with how many the next Save writes, and that Save writes them.
fn a_signal_file_with_corrected_values_is_not_edited(transport: Transport) {
    let mut rig = app_rig("signal-corrected", transport, None);
    let text = common::TONE.replace(
        r#"a = { module = "std.sine_osc", freq = 440 }"#,
        r#"a = { module = "std.osc", freq = 250000, shape = 1.0023 }"#,
    );
    fs::write(rig.dir.join("project.toml"), &text).unwrap();
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    assert_eq!(opened["loads"], true, "{opened}");
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    let status = rig.host().project_status().unwrap();
    assert!(!status.edited, "corrections do not edit it");
    assert_eq!(status.unsaved, 0, "nor are they unsaved");
    assert!(!status.revertible(), "nothing to revert");
    let refused = rig.request(&mut ws, 2, json!({"type": "project.revert"}), "error");
    assert_eq!(refused["code"], "not-edited", "{refused}");
    let app = rig.request(&mut ws, 3, json!({"type": "app.get"}), "app");
    assert_eq!(app["project"]["edited"], false);
    let warnings: Vec<String> = app["project"]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w.as_str().unwrap().to_owned())
        .collect();
    assert!(
        warnings.iter().any(|w| w.contains(
            "warning: /a.shape: value 1.0023 is not one of 0 sine, 1 saw, 2 square, 3 triangle: 1 plays"
        )) && warnings
            .iter()
            .any(|w| w.contains("warning: /a.freq: value 250000 is outside [0, 100000]: 100000 plays")),
        "{warnings:?}"
    );
    assert_eq!(
        warnings.last().map(String::as_str),
        Some("2 values will be written corrected on the next Save"),
        "{warnings:?}"
    );
    let described = rig.request(&mut ws, 4, json!({"type": "describe"}), "describe");
    assert_eq!(described["unsaved"]["count"], 0, "{}", described["unsaved"]);
    let shape = described["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["address"] == "/a.shape")
        .unwrap();
    assert_eq!(shape["base"], 1.0, "what plays");

    // Save writes the corrected values with the rest.
    rig.request(&mut ws, 5, json!({"type": "project.save"}), "saved");
    let unpacked = file.with_extension("check");
    let _ = fs::remove_dir_all(&unpacked);
    archive::unpack(&fs::read(&file).unwrap(), &unpacked).unwrap();
    let saved = fs::read_to_string(unpacked.join("project.toml")).unwrap();
    assert!(
        saved.contains(r#"a = { module = "std.osc", freq = 100000, shape = 1 }"#),
        "{saved}"
    );
    assert!(
        fs::read_to_string(working.join("project.toml"))
            .unwrap()
            .contains("shape = 1 }")
    );
    let status = rig.host().project_status().unwrap();
    assert!(!status.edited && !status.revertible(), "{status:?}");
    let app = rig.request(&mut ws, 6, json!({"type": "app.get"}), "app");
    assert_eq!(app["project"]["warnings"], json!([]), "{app}");
    let _ = fs::remove_dir_all(&unpacked);
    rig.finish();
}

/// TONE with `a` a `std.osc` whose `freq` and `shape` play corrected.
pub(super) fn corrected_tone() -> String {
    common::TONE.replace(
        r#"a = { module = "std.sine_osc", freq = 440 }"#,
        r#"a = { module = "std.osc", freq = 250000, shape = 1.0023 }"#,
    )
}

/// The `a` line of the project.toml in the `.signal` file `file`.
pub(super) fn a_line_of(file: &Path) -> String {
    let dir = file.with_extension("check-a");
    let _ = fs::remove_dir_all(&dir);
    archive::unpack(&fs::read(file).unwrap(), &dir).unwrap();
    let text = fs::read_to_string(dir.join("project.toml")).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    text.lines()
        .find(|l| l.starts_with("a ="))
        .unwrap()
        .to_owned()
}

/// Review of 5b54fc5, 1: a correction pending since the file was loaded is
/// written by Save only where the file still holds the value it was
/// corrected from, judged under the writer lock: a value another writer
/// put there meanwhile survives the Save; the other correction is written.
fn save_keeps_a_value_another_writer_changed(transport: Transport) {
    let mut rig = app_rig("signal-corrected-race", transport, None);
    fs::write(rig.dir.join("project.toml"), corrected_tone()).unwrap();
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    // Another writer, between the load and the Save (no step between, so
    // the host's panel still holds the correction of 1.0023).
    let path = working.join("project.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace("shape = 1.0023", "shape = 3")).unwrap();
    rig.host().save_document().unwrap();
    assert_eq!(
        a_line_of(&file),
        r#"a = { module = "std.osc", freq = 100000, shape = 3 }"#,
        "the outside value survives; the freq correction is written"
    );
    rig.finish();
}

/// `setup.get`'s `local.play.cue.channels`: this project's routing of
/// `cue` on this machine.
fn local_cue(rig: &mut Rig, ws: &mut common::Ws, id: u64) -> Value {
    let setup = rig.request(ws, id, json!({"type": "setup.get"}), "setup");
    setup["local"]["play"]["cue"]["channels"].clone()
}

/// The state folders under `local` that hold a `devices.local.toml`.
fn states(local: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(local)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join("devices.local.toml").is_file())
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

/// ADR 0038 §6, amendment of 2026-11-01 (review 2026-11-01,
/// adr-0051-prerequisites-and-local-state): a `.signal` project's routing
/// for this project on this machine is kept outside the project, in
/// `Local/<id>/` beside the (scratch) Setup, keyed by the id its saves
/// write in the archive's comment. Reopened, moved, it is found again; Save
/// As copies it to the new file's own id; the archive's entries are the
/// project's as before (no machine state, the same files), so renders are
/// untouched.
fn a_signal_project_keeps_its_routing_outside_the_file(transport: Transport) {
    let mut rig = app_rig("signal-local-state", transport, None);
    let file = packed(&rig, "tone");
    let local = rig.setup.with_file_name("Local");
    let folder = rig.dir.clone();
    let (mut ws, _) = rig.client();
    let open = |rig: &mut Rig, ws: &mut common::Ws, id: u64, path: &Path| {
        let opened = rig.request(
            ws,
            id,
            json!({"type": "project.open", "path": path.display().to_string(), "unsaved": "discard"}),
            "project",
        );
        assert_eq!(opened["loads"], true, "{opened}");
        PathBuf::from(opened["dir"].as_str().unwrap())
    };
    let working = open(&mut rig, &mut ws, 1, &file);
    assert_eq!(local_cue(&mut rig, &mut ws, 2), Value::Null);
    let routed = rig.request(
        &mut ws,
        3,
        json!({"type": "device.route", "role": "cue", "channels": [3, 4], "scope": "project"}),
        "applied",
    );
    assert_eq!(routed["routed"]["scope"], "project", "{routed}");
    assert_eq!(routed["routed"]["notes"], json!([]), "no .gitignore line");
    assert_eq!(local_cue(&mut rig, &mut ws, 4), json!([3, 4]));
    assert!(
        !working.join("devices.local.toml").exists(),
        "not in the working folder, which goes on close"
    );
    let first = states(&local);
    assert_eq!(first.len(), 1, "{first:?}");

    // Reopened before any save (the file records no id yet): found by path.
    open(&mut rig, &mut ws, 5, &folder);
    assert!(!working.exists(), "the working folder went");
    assert_eq!(
        local_cue(&mut rig, &mut ws, 6),
        Value::Null,
        "the folder's own"
    );
    open(&mut rig, &mut ws, 7, &file);
    assert_eq!(local_cue(&mut rig, &mut ws, 8), json!([3, 4]));

    // Saved: the id is the comment's, the entries the project's alone.
    rig.request(&mut ws, 9, json!({"type": "project.save"}), "saved");
    let bytes = fs::read(&file).unwrap();
    let id = archive::project_id(&bytes).unwrap().expect("an id");
    assert_eq!(first, vec![local.join(&id)]);
    assert!(
        archive::packs_to(&rig.dir, &bytes).unwrap(),
        "the same entries"
    );
    let unpacked = archive::unpack(&bytes, &rig.setup.with_file_name("check")).unwrap();
    assert!(
        !unpacked.files.iter().any(|f| f.contains("devices")),
        "{:?}",
        unpacked.files
    );
    let base = rig.setup.parent().unwrap().display().to_string();
    let raw = String::from_utf8_lossy(&bytes);
    assert!(!raw.contains(&base) && !raw.contains("channels = [3, 4]"));

    // Moved: found again by its id.
    let moved = rig.setup.with_file_name("moved.signal");
    open(&mut rig, &mut ws, 10, &folder);
    fs::rename(&file, &moved).unwrap();
    open(&mut rig, &mut ws, 11, &moved);
    assert_eq!(local_cue(&mut rig, &mut ws, 12), json!([3, 4]));

    // Save As: the new file's own id, the routing copied, each its own.
    let other = rig.setup.with_file_name("other.signal");
    rig.host().save_as(&other).unwrap();
    let other_id = archive::project_id(&fs::read(&other).unwrap())
        .unwrap()
        .expect("an id");
    assert_ne!(other_id, id);
    assert_eq!(states(&local), {
        let mut both = vec![local.join(&id), local.join(&other_id)];
        both.sort();
        both
    });
    rig.request(
        &mut ws,
        13,
        json!({"type": "device.route", "role": "cue", "channels": [5, 6], "scope": "project"}),
        "applied",
    );
    assert_eq!(local_cue(&mut rig, &mut ws, 14), json!([5, 6]));
    open(&mut rig, &mut ws, 15, &moved);
    assert_eq!(
        local_cue(&mut rig, &mut ws, 16),
        json!([3, 4]),
        "the original's own"
    );

    // Another project file, never opened here: no routing.
    let fresh = packed(&rig, "fresh");
    open(&mut rig, &mut ws, 17, &fresh);
    assert_eq!(local_cue(&mut rig, &mut ws, 18), Value::Null);
    rig.finish();
}

/// Review of 5b54fc5, 4: when the corrected values cannot be written (the
/// working folder read-only), the Save still saves, the corrections stay
/// pending and counted, and the message says why they were not written.
fn a_failed_correction_does_not_block_the_save(transport: Transport) {
    let mut rig = app_rig("signal-corrected-fail", transport, None);
    fs::write(rig.dir.join("project.toml"), corrected_tone()).unwrap();
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    let Some(guard) = common::ReadOnly::new(&working) else {
        rig.finish();
        return;
    };
    rig.request(&mut ws, 2, json!({"type": "project.save"}), "saved");
    drop(guard);
    assert_eq!(
        a_line_of(&file),
        r#"a = { module = "std.osc", freq = 250000, shape = 1.0023 }"#
    );
    let app = rig.request(&mut ws, 3, json!({"type": "app.get"}), "app");
    let message = app["message"].as_str().unwrap_or_default().to_owned();
    assert!(
        message.starts_with("saved; the corrected values were not written: "),
        "{app}"
    );
    let warnings = app["project"]["warnings"].to_string();
    assert!(
        warnings.contains("2 values will be written corrected on the next Save"),
        "{warnings}"
    );
    rig.finish();
}

/// M2.9-2 (ADR 0026 §5): a `panel.write` is a file in a `.signal`
/// project's working folder, so the project becomes edited (here the first
/// write of its generated panel, `ui/main.html` created), and Save packs it.
fn a_panel_write_marks_a_signal_project_edited(transport: Transport) {
    let mut rig = app_rig("signal-panel-write", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    assert!(!rig.host().project_status().unwrap().edited);
    let read = rig.request(
        &mut ws,
        2,
        json!({"type": "panel.read", "file": "main.html"}),
        "panel.read",
    );
    assert_eq!(read["exists"], false);
    let html = "\n  <div class=\"signal-cards\">\n    <section class=\"signal-card\">\n      <h2>out</h2>\n      <div class=\"row\">\n        <signal-fader bind=\"/out.gain\" taper=\"db\" label=\"gain\"></signal-fader>\n      </div>\n    </section>\n  </div>\n";
    let written = rig.request(
        &mut ws,
        3,
        json!({"type": "panel.write", "file": "main.html", "html": html, "base": null}),
        "panel.written",
    );
    assert_eq!(written["created"], true);
    assert!(working.join("ui/main.html").is_file());
    assert!(
        rig.host().project_status().unwrap().edited,
        "the write edits the project"
    );
    rig.wait(&mut ws, "edited", |got| {
        got.of("app")
            .filter(|a| a["project"]["edited"] == true)
            .cloned()
    });
    rig.request(&mut ws, 4, json!({"type": "project.save"}), "saved");
    assert!(!rig.host().project_status().unwrap().edited);
    let unpacked = file.with_extension("check");
    archive::unpack(&fs::read(&file).unwrap(), &unpacked).unwrap();
    assert!(
        fs::read_to_string(unpacked.join("ui/main.html"))
            .unwrap()
            .contains(html),
        "saved with the panel"
    );
    rig.finish();
}

/// M2.11-1 (ADR 0028 §7): a `pattern.write` is a file in a `.signal`
/// project's working folder, so the project becomes edited (here the first
/// write of a pattern no instance names yet), and Save packs it.
fn a_pattern_write_marks_a_signal_project_edited(transport: Transport) {
    let mut rig = app_rig("signal-pattern-write", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    assert!(!rig.host().project_status().unwrap().edited);
    let text = "schema_version = 1\nkind = \"steps\"\nsteps = 4\nstep = 0.25\n\n[lanes]\nkick = \"x.x.\"\n";
    let written = rig.request(
        &mut ws,
        2,
        json!({"type": "pattern.write", "name": "beat", "text": text, "base": null}),
        "pattern.written",
    );
    assert_eq!(written["created"], true);
    assert!(working.join("patterns/beat.toml").is_file());
    assert!(
        rig.host().project_status().unwrap().edited,
        "the write edits the project"
    );
    rig.request(&mut ws, 3, json!({"type": "project.save"}), "saved");
    assert!(!rig.host().project_status().unwrap().edited);
    let unpacked = file.with_extension("check");
    archive::unpack(&fs::read(&file).unwrap(), &unpacked).unwrap();
    assert_eq!(
        fs::read_to_string(unpacked.join("patterns/beat.toml")).unwrap(),
        text,
        "saved with the pattern"
    );
    rig.finish();
}

/// M2.9-3: stopped, a patch writes the file and pushes `graph` at once (no
/// watch reload to wait for), with the instance in it.
fn a_stopped_patch_writes_and_pushes_graph(transport: Transport) {
    let mut rig = app_rig("stopped-patch", transport, None);
    let (mut ws, _) = rig.client();
    let graph = rig.request(&mut ws, 1, json!({"type": "graph"}), "graph");
    assert_eq!(graph["planVersion"], Value::Null);
    let base = graph["files"][""].as_str().unwrap().to_owned();
    // The push comes before the reply.
    common::send(
        &mut ws,
        json!({"type": "patch", "id": 2, "level": "", "base": base, "ops": [
            {"op": "instance.add", "name": "svf", "module": "std.svf", "x": 10, "y": 20},
            {"op": "connection.add", "from": "b.out", "to": "svf.in"}]}),
    );
    let pushed = rig.wait(&mut ws, "graph with svf", |got| {
        got.of("graph")
            .filter(|g| {
                g.get("id").is_none()
                    && g["top"]["instances"]
                        .as_array()
                        .is_some_and(|i| i.iter().any(|i| i["name"] == "svf"))
            })
            .cloned()
    });
    let patched = rig.reply(&mut ws, 2, "patched");
    let text = fs::read_to_string(rig.dir.join("project.toml")).unwrap();
    assert!(text.contains("svf = { module = \"std.svf\" }\n"), "{text}");
    assert_eq!(
        patched["base"],
        signal_ui::panel_write::sha256_hex(text.as_bytes())
    );
    assert_eq!(
        pushed["layout"]["positions"][""]["svf"],
        json!({"x": 10, "y": 20})
    );
    assert_eq!(pushed["files"][""], patched["base"]);
    assert_eq!(pushed["planVersion"], Value::Null, "still stopped");
    rig.finish();
}

/// M2.9-3: a patch edits a `.signal` project's working folder: edited.
fn a_patch_marks_a_signal_project_edited(transport: Transport) {
    let mut rig = app_rig("signal-patch", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    assert!(!rig.host().project_status().unwrap().edited);
    let graph = rig.request(&mut ws, 2, json!({"type": "graph"}), "graph");
    rig.request(
        &mut ws,
        3,
        json!({"type": "patch", "level": "", "base": graph["files"][""], "ops": [{"op": "instance.remove", "name": "env"}]}),
        "patched",
    );
    assert!(
        rig.host().project_status().unwrap().edited,
        "the patch edits the project"
    );
    rig.wait(&mut ws, "edited", |got| {
        got.of("app")
            .filter(|a| a["project"]["edited"] == true)
            .cloned()
    });
    rig.finish();
}

crate::both!(
    a_signal_file_opens_in_a_working_folder,
    a_signal_file_with_corrected_values_is_not_edited,
    save_keeps_a_value_another_writer_changed,
    a_signal_project_keeps_its_routing_outside_the_file,
    a_failed_correction_does_not_block_the_save,
    a_panel_write_marks_a_signal_project_edited,
    a_pattern_write_marks_a_signal_project_edited,
    a_stopped_patch_writes_and_pushes_graph,
    a_patch_marks_a_signal_project_edited,
);
