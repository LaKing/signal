//! A restore undone, and what stays out of one.

use std::fs;

use serde_json::{Value, json};
use signal_project::snapshot::{self, SNAPSHOTS_FILE};

use super::common::{Options, ReadOnly, Transport, rig};
use super::{commit, common, control, describe, drain, tone};

/// The owner's decision of 2026-10-24 ("legyen egy undo snapshot"): a
/// restore keeps what it replaces as the undo snapshot; undo brings those
/// values back exactly (written and live), and a second undo redoes. The
/// undo snapshot sits apart from the named ones, and the file after the
/// redo is byte for byte the file after the restore.
fn undo_restores_and_a_second_undo_redoes(transport: Transport) {
    let mut rig = tone("snapshot-undo", transport);
    let (mut ws, _) = rig.client();
    let snapshots_path = rig.dir.join(SNAPSHOTS_FILE);
    commit(&mut rig, &mut ws, 1, "/a.freq", 330.0);
    rig.request(
        &mut ws,
        2,
        json!({"type": "snapshot.save", "name": "A"}),
        "snapshot.saved",
    );
    let list = rig.request(&mut ws, 3, json!({"type": "snapshot.list"}), "snapshots");
    assert_eq!(list["undo"], false);
    let nothing = rig.request(&mut ws, 4, json!({"type": "snapshot.undo"}), "error");
    assert_eq!(nothing["code"], "unknown-snapshot");
    // Later: a commit and an unsaved live value.
    commit(&mut rig, &mut ws, 5, "/a.freq", 500.0);
    rig.request(
        &mut ws,
        6,
        json!({"type": "set", "address": "/b.freq", "value": 100}),
        "ack",
    );
    let before = describe(&mut rig, &mut ws, 7);
    let restored = rig.request(
        &mut ws,
        8,
        json!({"type": "snapshot.restore", "name": "A"}),
        "snapshot.restored",
    );
    assert_eq!(
        restored["restored"],
        before["controls"].as_array().unwrap().len()
    );
    let after_restore = fs::read(&snapshots_path).unwrap();
    let list = rig.request(&mut ws, 9, json!({"type": "snapshot.list"}), "snapshots");
    assert_eq!(list["undo"], true);
    assert_eq!(list["undoValues"]["/a.freq"], 500.0);
    assert_eq!(
        list["undoValues"]["/b.freq"], 100.0,
        "the live value, as it played"
    );
    assert_eq!(
        list["snapshots"].as_array().unwrap().len(),
        1,
        "the undo snapshot is no named one"
    );
    let undone = rig.request(
        &mut ws,
        10,
        json!({"type": "snapshot.undo", "base": list["base"]}),
        "snapshot.undone",
    );
    assert_eq!(undone["name"], "undo");
    let back = describe(&mut rig, &mut ws, 11);
    for c in before["controls"].as_array().unwrap() {
        let address = c["address"].as_str().unwrap();
        assert_eq!(
            control(&back, address)["base"],
            c["base"],
            "{address} exactly as before"
        );
    }
    assert_eq!(back["unsaved"]["count"], 0, "{}", back["unsaved"]);
    let text = fs::read_to_string(rig.dir.join("project.toml")).unwrap();
    assert!(text.contains("freq = 500"), "{text}");
    assert!(text.contains("freq = 100"), "{text}");
    // Undo again: the restore is redone.
    rig.request(
        &mut ws,
        12,
        json!({"type": "snapshot.undo"}),
        "snapshot.undone",
    );
    let redone = describe(&mut rig, &mut ws, 13);
    assert_eq!(control(&redone, "/a.freq")["base"], 330.0);
    assert_eq!(control(&redone, "/b.freq")["base"], 220.0);
    assert_eq!(
        fs::read(&snapshots_path).unwrap(),
        after_restore,
        "byte-stable"
    );
    rig.finish();
}

/// If the undo snapshot cannot be written (a conflict, a folder that
/// refuses the write), the restore does not happen: nothing is written or
/// sent, and the reply says why.
fn a_failed_undo_write_blocks_the_restore(transport: Transport) {
    let mut rig = tone("snapshot-undo-blocked", transport);
    let (mut ws, _) = rig.client();
    fs::write(
        rig.dir.join(SNAPSHOTS_FILE),
        "schema_version = 1\n\n[snapshots.old]\n\"/a.freq\" = 330\n",
    )
    .unwrap();
    let path = rig.dir.join("project.toml");
    let text = fs::read_to_string(&path).unwrap();
    let stale = rig.request(
        &mut ws,
        1,
        json!({"type": "snapshot.restore", "name": "old", "base": "0".repeat(64)}),
        "error",
    );
    assert_eq!(stale["code"], "conflict", "{stale}");
    if let Some(read_only) = ReadOnly::new(&rig.dir) {
        let refused = rig.request(
            &mut ws,
            2,
            json!({"type": "snapshot.restore", "name": "old"}),
            "error",
        );
        assert_eq!(refused["code"], "write-failed", "{refused}");
        assert!(
            refused["message"]
                .as_str()
                .unwrap()
                .contains(SNAPSHOTS_FILE),
            "{refused}"
        );
        drop(read_only);
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), text, "nothing written");
    let now = describe(&mut rig, &mut ws, 3);
    assert_eq!(control(&now, "/a.freq")["base"], 440.0, "nothing sent");
    assert_eq!(now["unsaved"]["count"], 0);
    assert!(!snapshot::read(&rig.dir).unwrap().0.undo.is_some());
    rig.finish();
}

/// The owner's decision of 2026-10-24 ("lehessen állítani hogy a
/// snapshotokba bekerüljön vagy nem a tulajdonságaiban"): a control left
/// out of snapshots (`snapshot.exclude`, its name in the instance's
/// `snapshot_exclude`) is not saved, a restore of an older snapshot that
/// holds it leaves it alone (skipped, `excluded`), and the undo snapshot
/// does not hold it either. Writing the property reloads nothing.
fn excluded_controls_survive_save_restore_and_undo(transport: Transport) {
    let mut rig = tone("snapshot-exclude", transport);
    let (mut ws, _) = rig.client();
    let path = rig.dir.join("project.toml");
    let excluded = rig.request(
        &mut ws,
        1,
        json!({"type": "snapshot.exclude", "address": "/out.gain", "exclude": true}),
        "snapshot.excluded",
    );
    assert_eq!(excluded["written"], true);
    let text = fs::read_to_string(&path).unwrap();
    assert!(
        text.contains(
            "out = { module = \"std.audio_out\", gain = 0.5, snapshot_exclude = [\"gain\"] }"
        ),
        "{text}"
    );
    rig.no_reload(&mut ws, 300);
    assert_eq!(
        control(&describe(&mut rig, &mut ws, 2), "/out.gain")["inSnapshots"],
        false
    );
    let saved = rig.request(
        &mut ws,
        3,
        json!({"type": "snapshot.save", "name": "S"}),
        "snapshot.saved",
    );
    let (all, _) = snapshot::read(&rig.dir).unwrap();
    assert!(!all.snapshots["S"].contains_key("/out.gain"), "{saved}");
    commit(&mut rig, &mut ws, 4, "/out.gain", 0.25);
    // An older snapshot that still holds the gain.
    let mut text = fs::read_to_string(rig.dir.join(SNAPSHOTS_FILE)).unwrap();
    text.push_str("\n[snapshots.old]\n\"/a.freq\" = 300\n\"/out.gain\" = 0.9\n");
    fs::write(rig.dir.join(SNAPSHOTS_FILE), text).unwrap();
    let restored = rig.request(
        &mut ws,
        5,
        json!({"type": "snapshot.restore", "name": "old"}),
        "snapshot.restored",
    );
    assert_eq!(
        restored["skipped"],
        json!([{"address": "/out.gain", "reason": "excluded"}])
    );
    assert_eq!(restored["written"], json!(["/a.freq"]));
    let (all, _) = snapshot::read(&rig.dir).unwrap();
    assert!(!all.undo.as_ref().unwrap().contains_key("/out.gain"));
    rig.request(
        &mut ws,
        6,
        json!({"type": "snapshot.undo"}),
        "snapshot.undone",
    );
    let now = describe(&mut rig, &mut ws, 7);
    assert_eq!(
        control(&now, "/out.gain")["base"],
        0.25,
        "left alone throughout"
    );
    assert_eq!(control(&now, "/a.freq")["base"], 440.0);
    // Back into snapshots: the key goes.
    rig.request(
        &mut ws,
        8,
        json!({"type": "snapshot.exclude", "address": "/out.gain", "exclude": false}),
        "snapshot.excluded",
    );
    assert!(
        !fs::read_to_string(&path)
            .unwrap()
            .contains("snapshot_exclude")
    );
    let bad = rig.request(
        &mut ws,
        9,
        json!({"type": "snapshot.exclude", "address": "/a/inner.freq"}),
        "error",
    );
    assert_eq!(bad["code"], "not-editable");
    rig.finish();
}

/// `chflags uchg` on `path` (macOS: the file cannot be replaced, so a
/// rename over it fails while it still reads), undone when dropped.
pub(super) struct Immutable(pub(super) std::path::PathBuf);

impl Immutable {
    pub(super) fn new(path: &std::path::Path) -> Option<Immutable> {
        let done = std::process::Command::new("chflags")
            .arg("uchg")
            .arg(path)
            .status()
            .is_ok_and(|s| s.success());
        if !done {
            eprintln!("skipping: chflags uchg is not available");
        }
        done.then(|| Immutable(path.to_owned()))
    }
}

impl Drop for Immutable {
    fn drop(&mut self) {
        let _ = std::process::Command::new("chflags")
            .arg("nouchg")
            .arg(&self.0)
            .status();
    }
}

/// Review 3 of 2026-10-24, 1 (the operator's decision): a restore whose
/// project.toml write fails (an immutable file) still sends its values;
/// playing, the new undo snapshot is kept, since it holds what played
/// before (here a live value never saved), and undo brings that back.
/// Stopped (nothing reaches an engine), the undo snapshot from before is
/// put back. Both writes are under one lock.
fn a_failed_restore_keeps_what_played_for_undo(transport: Transport) {
    let mut rig = tone("snapshot-undo-kept", transport);
    let (mut ws, _) = rig.client();
    fs::write(
        rig.dir.join(SNAPSHOTS_FILE),
        "schema_version = 1\n\n[snapshots.s]\n\"/b.freq\" = 330\n\n[snapshots.t]\n\"/b.freq\" = 550\n",
    )
    .unwrap();
    // A live value the file does not hold.
    rig.request(
        &mut ws,
        1,
        json!({"type": "set", "address": "/b.freq", "value": 100}),
        "ack",
    );
    let path = rig.dir.join("project.toml");
    let Some(locked) = Immutable::new(&path) else {
        return rig.finish();
    };
    let refused = rig.request(
        &mut ws,
        2,
        json!({"type": "snapshot.restore", "name": "s"}),
        "error",
    );
    assert_eq!(refused["code"], "write-failed", "{refused}");
    assert_eq!(refused["undoSnapshot"], "new", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("holds what played before"),
        "{refused}"
    );
    assert_eq!(
        snapshot::read(&rig.dir).unwrap().0.undo.unwrap()["/b.freq"],
        100.0,
        "the live value that played"
    );
    drop(locked);
    rig.request(
        &mut ws,
        3,
        json!({"type": "snapshot.undo"}),
        "snapshot.undone",
    );
    let now = describe(&mut rig, &mut ws, 4);
    assert_eq!(
        control(&now, "/b.freq")["base"],
        100.0,
        "the live value is back"
    );

    // Stopped: nothing reaches an engine, so the undo snapshot from before
    // is put back.
    rig.request(&mut ws, 5, json!({"type": "transport.stop"}), "transport");
    let before = fs::read(rig.dir.join(SNAPSHOTS_FILE)).unwrap();
    let Some(locked) = Immutable::new(&path) else {
        return rig.finish();
    };
    let refused = rig.request(
        &mut ws,
        6,
        json!({"type": "snapshot.restore", "name": "t"}),
        "error",
    );
    drop(locked);
    assert_eq!(refused["undoSnapshot"], "previous", "{refused}");
    assert_eq!(fs::read(rig.dir.join(SNAPSHOTS_FILE)).unwrap(), before);
    rig.finish();
}

/// The operator's decision (review 2, 5): the undo snapshot holds only the
/// controls this restore can change, so an undo never reverts a later edit
/// of another control; a restore that changes nothing (every entry
/// skipped) leaves the undo snapshot as it was.
fn the_undo_snapshot_holds_what_the_restore_changes(transport: Transport) {
    let mut rig = tone("snapshot-undo-scope", transport);
    let (mut ws, _) = rig.client();
    fs::write(
        rig.dir.join(SNAPSHOTS_FILE),
        "schema_version = 1\n\n[snapshots.few]\n\"/a.freq\" = 330\n\"/gone.freq\" = 3\n\n[snapshots.none]\n\"/gone.freq\" = 3\n",
    )
    .unwrap();
    rig.request(
        &mut ws,
        1,
        json!({"type": "snapshot.restore", "name": "few"}),
        "snapshot.restored",
    );
    let undo = snapshot::read(&rig.dir).unwrap().0.undo.unwrap();
    assert_eq!(
        undo.keys().map(String::as_str).collect::<Vec<_>>(),
        ["/a.freq"],
        "only what the restore can change"
    );
    commit(&mut rig, &mut ws, 2, "/b.freq", 123.0);
    let kept = fs::read(rig.dir.join(SNAPSHOTS_FILE)).unwrap();
    rig.request(
        &mut ws,
        3,
        json!({"type": "snapshot.restore", "name": "none"}),
        "snapshot.restored",
    );
    assert_eq!(
        fs::read(rig.dir.join(SNAPSHOTS_FILE)).unwrap(),
        kept,
        "nothing to change: the undo snapshot stays"
    );
    rig.request(
        &mut ws,
        4,
        json!({"type": "snapshot.undo"}),
        "snapshot.undone",
    );
    let now = describe(&mut rig, &mut ws, 5);
    assert_eq!(control(&now, "/a.freq")["base"], 440.0);
    assert_eq!(
        control(&now, "/b.freq")["base"],
        123.0,
        "a later edit stays"
    );
    rig.finish();
}

/// Review 2 of 2026-10-24, 1: an edit of project.toml the watch has not
/// applied yet is not taken as applied by a `snapshot.exclude` right after
/// it: the reload still sends it.
fn an_exclude_does_not_swallow_a_pending_edit(transport: Transport) {
    let mut rig = tone("snapshot-exclude-pending", transport);
    let (mut ws, _) = rig.client();
    let sub = rig.watch_parameter(&mut ws, 1, "/a.freq");
    let path = rig.dir.join("project.toml");
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("freq = 440", "freq = 880");
    fs::write(&path, edited).unwrap();
    rig.request(
        &mut ws,
        2,
        json!({"type": "snapshot.exclude", "address": "/out.gain"}),
        "snapshot.excluded",
    );
    rig.wait_base(&mut ws, sub, 880.0);
    assert!(fs::read_to_string(&path).unwrap().contains("freq = 880"));
    rig.finish();
}

/// Review 2 of 2026-10-24, 3: stopped, `snapshot.exclude` checks the
/// control on the files as read under the lock, not on a panel from before
/// another program's edit; a name that would stop the project planning is
/// refused and nothing is written.
fn an_exclude_is_checked_on_the_files(transport: Transport) {
    let mut rig = tone("snapshot-exclude-checked", transport);
    let (mut ws, _) = rig.client();
    rig.request(&mut ws, 1, json!({"type": "transport.stop"}), "transport");
    let path = rig.dir.join("project.toml");
    // `env` becomes an oscillator: it has no `decay_ms` any more.
    let edited = fs::read_to_string(&path).unwrap().replace(
        "env = { module = \"std.exp_env\", decay_ms = 50 }",
        "env = { module = \"std.sine_osc\" }",
    );
    fs::write(&path, &edited).unwrap();
    let refused = rig.request(
        &mut ws,
        2,
        json!({"type": "snapshot.exclude", "address": "/env.decay_ms"}),
        "error",
    );
    assert_eq!(refused["code"], "does-not-load", "{refused}");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        edited,
        "nothing written"
    );
    rig.finish();
}

/// Review 3 of 2026-10-24, 2: in a project that includes another (ADR
/// 0035), the running project is not rebuilt by an exclusion, but the
/// panel is: `describe` is pushed with the control out of snapshots, and a
/// save leaves it out.
fn an_exclude_with_includes_updates_the_panel(transport: Transport) {
    let base = std::env::temp_dir().join(format!(
        "signal-ui-include-source-{transport:?}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    let included = base.join("inc");
    fs::create_dir_all(&included).unwrap();
    fs::write(
        included.join("project.toml"),
        "schema_version = 1\n\n[project]\nname = \"inc\"\nsample_rate = 48000\nseed = 2\n\n[instances]\nosc = { module = \"std.sine_osc\", freq = 110 }\nout = { module = \"std.audio_out\", gain = 0.5 }\n\n[wiring]\nconnections = [{ from = \"osc.out\", to = \"out.l\" }]\n",
    )
    .unwrap();
    let host = base.join("host");
    fs::create_dir_all(&host).unwrap();
    fs::write(
        host.join("project.toml"),
        common::TONE.replace(
            "[wiring]",
            &format!(
                "inc = {{ project = \"{}\" }}\n\n[wiring]",
                included.display()
            ),
        ),
    )
    .unwrap();
    let mut rig = rig(
        "snapshot-include",
        Options {
            transport,
            project: Some(host),
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let (mut other, _) = rig.client();
    drain(&mut rig, &mut other, 200);
    rig.request(
        &mut ws,
        1,
        json!({"type": "snapshot.exclude", "address": "/a.freq"}),
        "snapshot.excluded",
    );
    let pushed: Vec<Value> = drain(&mut rig, &mut other, 300)
        .into_iter()
        .filter(|m| m["type"] == "describe")
        .collect();
    assert!(!pushed.is_empty(), "describe is pushed");
    assert_eq!(
        control(pushed.last().unwrap(), "/a.freq")["inSnapshots"],
        false
    );
    rig.request(
        &mut ws,
        2,
        json!({"type": "snapshot.save", "name": "S"}),
        "snapshot.saved",
    );
    let (all, _) = snapshot::read(&rig.dir).unwrap();
    assert!(!all.snapshots["S"].contains_key("/a.freq"));
    assert!(all.snapshots["S"].contains_key("/b.freq"));
    rig.finish();
    let _ = fs::remove_dir_all(&base);
}

/// Review 3 of 2026-10-24, 5: a name in `snapshot_exclude` that is no
/// parameter any more (another program changed the module) stops the
/// project planning; putting it back in (`exclude: false`) removes it
/// without a control to check, since the text plans afterwards.
fn a_stale_exclusion_can_be_removed(transport: Transport) {
    let mut rig = tone("snapshot-exclude-stale", transport);
    let (mut ws, _) = rig.client();
    rig.request(
        &mut ws,
        1,
        json!({"type": "snapshot.exclude", "address": "/env.decay_ms"}),
        "snapshot.excluded",
    );
    rig.request(&mut ws, 2, json!({"type": "transport.stop"}), "transport");
    let path = rig.dir.join("project.toml");
    let stale = fs::read_to_string(&path).unwrap().replace(
        "module = \"std.exp_env\", decay_ms = 50,",
        "module = \"std.sine_osc\",",
    );
    assert!(
        stale.contains("snapshot_exclude = [\"decay_ms\"]"),
        "{stale}"
    );
    fs::write(&path, &stale).unwrap();
    let removed = rig.request(
        &mut ws,
        3,
        json!({"type": "snapshot.exclude", "address": "/env.decay_ms", "exclude": false}),
        "snapshot.excluded",
    );
    assert_eq!(removed["written"], true);
    let text = fs::read_to_string(&path).unwrap();
    assert!(!text.contains("snapshot_exclude"), "{text}");
    assert!(
        text.contains("env = { module = \"std.sine_osc\" }"),
        "{text}"
    );
    // Leaving it out again is refused: it is no control.
    let refused = rig.request(
        &mut ws,
        4,
        json!({"type": "snapshot.exclude", "address": "/env.decay_ms"}),
        "error",
    );
    assert_eq!(refused["code"], "does-not-load", "{refused}");
    rig.finish();
}

crate::both!(
    an_exclude_with_includes_updates_the_panel,
    a_stale_exclusion_can_be_removed,
    a_failed_restore_keeps_what_played_for_undo,
    the_undo_snapshot_holds_what_the_restore_changes,
    an_exclude_does_not_swallow_a_pending_edit,
    an_exclude_is_checked_on_the_files,
    undo_restores_and_a_second_undo_redoes,
    a_failed_undo_write_blocks_the_restore,
    excluded_controls_survive_save_restore_and_undo,
);
