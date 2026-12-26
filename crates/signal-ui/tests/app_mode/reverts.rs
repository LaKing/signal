//! Revert to the saved file.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use signal_project::archive;
use signal_ui::setup::Setup;

use super::common::{Rig, Transport};
use super::{app_rig, app_rig_with, commit, common, gain_in, gain_of, packed};

/// The file at `name` inside the `.signal` file `file`, if it holds one.
fn file_in(file: &Path, name: &str) -> Option<String> {
    let dir = file.with_extension("check");
    let _ = fs::remove_dir_all(&dir);
    archive::unpack(&fs::read(file).unwrap(), &dir).unwrap();
    let text = fs::read_to_string(dir.join(name)).ok();
    fs::remove_dir_all(&dir).unwrap();
    text
}

/// The owner's request of 2026-10-25 ("jó lenne egy file revert is"):
/// `project.revert` lets a `.signal` project's changes since its last Save
/// go (a commit to `project.toml`, a snapshot, a pattern) and opens the file
/// again, as `project.open` of it with `unsaved: "discard"`: a new working
/// folder, the old one removed, not edited, playing from frame 0 again.
fn revert_opens_the_saved_file_again(transport: Transport) {
    let mut rig = app_rig_with("signal-revert", transport, None, true);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    // The saved version: a commit and a snapshot, written to the file.
    commit(&mut rig, &mut ws, 2, 0.25);
    rig.request(
        &mut ws,
        3,
        json!({"type": "snapshot.save", "name": "saved"}),
        "snapshot.saved",
    );
    rig.request(&mut ws, 4, json!({"type": "project.save"}), "saved");
    let snapshots = file_in(&file, "snapshots.toml").expect("saved with its snapshot");
    assert!(snapshots.contains("saved"), "{snapshots}");
    let status = rig.host().project_status().unwrap();
    assert!(!status.edited);
    assert!(!status.revertible(), "nothing to go back from");
    let working = status.dir;

    // Changes since: another value, another snapshot, a new pattern.
    commit(&mut rig, &mut ws, 5, 0.75);
    rig.request(
        &mut ws,
        6,
        json!({"type": "snapshot.save", "name": "later"}),
        "snapshot.saved",
    );
    let text = "schema_version = 1\nkind = \"steps\"\nsteps = 4\nstep = 0.25\n\n[lanes]\nkick = \"x.x.\"\n";
    rig.request(
        &mut ws,
        7,
        json!({"type": "pattern.write", "name": "beat", "text": text, "base": null}),
        "pattern.written",
    );
    assert!(gain_in(&working).contains("gain = 0.75"));
    assert!(working.join("patterns/beat.toml").is_file());
    let status = rig.host().project_status().unwrap();
    assert!(status.edited && status.revertible());

    let reverted = rig.request(&mut ws, 8, json!({"type": "project.revert"}), "project");
    assert_eq!(reverted["file"], file.display().to_string());
    assert_eq!(reverted["loads"], true, "{reverted}");
    let dir = PathBuf::from(reverted["dir"].as_str().unwrap());
    assert_ne!(dir, working, "unpacked again into a new working folder");
    assert!(!working.exists(), "the old working folder is removed");
    assert!(gain_in(&dir).contains("gain = 0.25"), "the file's value");
    assert_eq!(
        fs::read_to_string(dir.join("snapshots.toml")).unwrap(),
        snapshots,
        "the file's snapshots"
    );
    assert!(
        !dir.join("patterns/beat.toml").exists(),
        "the new pattern goes"
    );
    assert!(
        gain_of(&file).contains("gain = 0.25"),
        "the file is untouched"
    );
    let status = rig.host().project_status().unwrap();
    assert_eq!(status.dir, dir);
    assert_eq!(status.file.as_deref(), Some(file.as_path()));
    assert!(!status.edited);
    assert_eq!(status.unsaved, 0);
    assert_eq!(Setup::load(&rig.setup).0.last_project, Some(file.clone()));
    let described = rig.wait(&mut ws, "describe playing", |got| {
        got.of("describe")
            .filter(|d| d.get("id").is_none() && d["playing"] == true)
            .cloned()
    });
    assert_eq!(described["playing"], true, "played again");
    rig.finish();
}

/// Revert waits for a Save still running: the file it opens again is the
/// one that Save wrote, so the edit saved is kept.
fn revert_waits_for_a_pending_save(transport: Transport) {
    let mut rig = app_rig("signal-revert-save", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    commit(&mut rig, &mut ws, 2, 0.25);
    rig.host().document().unwrap().hold_saves(true);
    let (answer, answered) = std::sync::mpsc::channel();
    rig.host().save_document_then(Box::new(move |result| {
        let _ = answer.send(result);
    }));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while rig.host().document().unwrap().saves_held() == 0 {
        assert!(std::time::Instant::now() < until, "no save started");
        rig.pump();
    }
    assert!(gain_of(&file).contains("gain = 0.5"), "not written yet");
    // An edit after the Save packed: still a change to revert once it is
    // written.
    commit(&mut rig, &mut ws, 3, 0.75);
    let release = rig.host().document().unwrap().save_releaser();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        release();
    });
    rig.host().revert_project().unwrap();
    releaser.join().unwrap();
    assert_eq!(answered.try_recv(), Ok(Ok(())), "the Save, answered first");
    assert!(
        gain_of(&file).contains("gain = 0.25"),
        "the Save was written"
    );
    let status = rig.host().project_status().unwrap();
    assert_ne!(status.dir, working);
    assert!(!working.exists());
    assert!(
        gain_in(&status.dir).contains("gain = 0.25"),
        "opened again from what the Save wrote"
    );
    assert!(!status.edited);
    rig.finish();
}

/// The window's message names what let the unsaved values go: Revert to
/// Saved says they were discarded by it; opening another project keeps its
/// own wording.
fn revert_says_its_unsaved_edits_were_discarded(transport: Transport) {
    let mut rig = app_rig("signal-revert-unsaved", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    // A commit whose write fails stays an unsaved live value.
    let Some(read_only) = common::ReadOnly::new(&working) else {
        return rig.finish();
    };
    let refused = rig.request(
        &mut ws,
        2,
        json!({"type": "commit", "address": "/out.gain", "value": 0.125}),
        "error",
    );
    drop(read_only);
    assert_eq!(refused["code"], "write-failed");
    rig.unsaved(&mut ws, "listed", |u| u["count"] == 1);
    let status = rig.host().project_status().unwrap();
    assert_eq!(status.unsaved, 1);
    assert!(!status.edited && status.revertible(), "unsaved live values");
    rig.request(&mut ws, 3, json!({"type": "project.revert"}), "project");
    let app = rig.request(&mut ws, 4, json!({"type": "app.get"}), "app");
    assert_eq!(
        app["message"], "1 unsaved edit was discarded by Revert to Saved",
        "{app}"
    );
    assert!(!working.exists());

    // Opening another project keeps its wording.
    let working = rig.host().project_status().unwrap().dir;
    let Some(read_only) = common::ReadOnly::new(&working) else {
        return rig.finish();
    };
    rig.request(
        &mut ws,
        5,
        json!({"type": "commit", "address": "/out.gain", "value": 0.25}),
        "error",
    );
    drop(read_only);
    rig.unsaved(&mut ws, "listed again", |u| u["count"] == 1);
    let folder = rig.dir.display().to_string();
    rig.request(
        &mut ws,
        6,
        json!({"type": "project.open", "path": folder, "unsaved": "discard"}),
        "project",
    );
    let app = rig.request(&mut ws, 7, json!({"type": "app.get"}), "app");
    assert_eq!(
        app["message"], "1 unsaved edit of the previous project was not written",
        "{app}"
    );
    rig.finish();
}

/// Second-opinion review: a Save As in flight decides which file Revert to
/// Saved opens again. `project.revert` finishes it first, so the new file
/// (with what it saved) is reopened, not the old one.
fn revert_follows_a_save_as_in_flight(transport: Transport) {
    let mut rig = app_rig("signal-revert-save-as", transport, None);
    let file = packed(&rig, "tone");
    let other = file.with_file_name("other.signal");
    let (mut ws, _) = rig.client();
    rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    commit(&mut rig, &mut ws, 2, 0.25);
    rig.host().document().unwrap().hold_saves(true);
    let (answer, answered) = std::sync::mpsc::channel();
    rig.host().save_as_then(
        &other,
        Box::new(move |result| {
            let _ = answer.send(result);
        }),
    );
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while rig.host().document().unwrap().saves_held() == 0 {
        assert!(std::time::Instant::now() < until, "no save started");
        rig.pump();
    }
    // A change after the Save As packed, to revert.
    commit(&mut rig, &mut ws, 3, 0.75);
    let release = rig.host().document().unwrap().save_releaser();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        release();
    });
    let reverted = rig.request(&mut ws, 4, json!({"type": "project.revert"}), "project");
    releaser.join().unwrap();
    assert_eq!(
        answered.try_recv(),
        Ok(Ok(())),
        "the Save As, answered first"
    );
    assert_eq!(
        reverted["file"],
        other.display().to_string(),
        "the new file"
    );
    let dir = PathBuf::from(reverted["dir"].as_str().unwrap());
    assert!(
        gain_in(&dir).contains("gain = 0.25"),
        "what the Save As wrote"
    );
    assert!(
        gain_of(&file).contains("gain = 0.5"),
        "the old file untouched"
    );
    assert!(!rig.host().project_status().unwrap().edited);
    rig.finish();
}

/// Second-opinion review: Revert to Saved refuses when there is nothing to
/// revert (`not-edited`), and when the file is gone, corrupt or a folder
/// now (`archive`); refused, the working folder keeps its edits, the
/// project stays edited and plays on.
fn a_refused_revert_keeps_the_edits(transport: Transport) {
    let mut rig = app_rig_with("signal-revert-refused", transport, None, true);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    let refused = rig.request(&mut ws, 2, json!({"type": "project.revert"}), "error");
    assert_eq!(refused["code"], "not-edited", "{refused}");
    assert_eq!(rig.host().project_status().unwrap().dir, working);

    commit(&mut rig, &mut ws, 3, 0.25);
    let refused_with = |rig: &mut Rig, ws: &mut common::Ws, id: u64, what: &str| {
        let refused = rig.request(ws, id, json!({"type": "project.revert"}), "error");
        assert_eq!(refused["code"], "archive", "{what}: {refused}");
        let status = rig.host().project_status().unwrap();
        assert_eq!(status.dir, working, "{what}");
        assert!(status.edited, "{what}: still edited");
        assert!(gain_in(&working).contains("gain = 0.25"), "{what}: kept");
        let app = rig.request(ws, id + 1, json!({"type": "app.get"}), "app");
        assert_eq!(app["playing"], true, "{what}: plays on");
        refused["message"].as_str().unwrap().to_owned()
    };
    fs::write(&file, b"not a zip").unwrap();
    refused_with(&mut rig, &mut ws, 4, "corrupt");
    fs::remove_file(&file).unwrap();
    let message = refused_with(&mut rig, &mut ws, 6, "removed");
    assert!(message.contains("is no longer a file"), "{message}");
    fs::create_dir(&file).unwrap();
    let message = refused_with(&mut rig, &mut ws, 8, "a folder");
    assert!(message.contains("is no longer a file"), "{message}");
    fs::remove_dir(&file).unwrap();
    rig.finish();
}

/// A folder project is written straight to its files: it has no saved
/// version, so Revert to Saved does not apply (`no-file`) and changes
/// nothing.
fn a_folder_project_is_not_reverted(transport: Transport) {
    let mut rig = app_rig("folder-revert", transport, None);
    let (mut ws, _) = rig.client();
    commit(&mut rig, &mut ws, 1, 0.25);
    let status = rig.host().project_status().unwrap();
    assert_eq!(status.file, None);
    assert!(!status.revertible());
    let refused = rig.request(&mut ws, 2, json!({"type": "project.revert"}), "error");
    assert_eq!(refused["code"], "no-file");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains("no saved version to revert to"),
        "{refused}"
    );
    assert!(rig.host().revert_project().is_err());
    assert_eq!(rig.host().project_status().unwrap().dir, rig.dir);
    assert!(gain_in(&rig.dir).contains("gain = 0.25"), "nothing let go");
    rig.finish();
}

/// AC4-AC7 in the app: a refused archive opens nothing (the open project
/// stays, no working folder is left) and the reason is named.
fn a_refused_archive_opens_nothing(transport: Transport) {
    let mut rig = app_rig("signal-refused", transport, None);
    let open_root = rig.setup.with_file_name("Open");
    let bad = rig.setup.with_file_name("bad.signal");
    fs::write(&bad, "not a zip").unwrap();
    let (mut ws, _) = rig.client();
    let refused = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": bad.display().to_string()}),
        "error",
    );
    assert_eq!(refused["code"], "archive");
    let message = refused["message"].as_str().unwrap();
    assert!(
        message.contains("bad.signal was not opened: not a .signal archive"),
        "{message}"
    );
    let app = rig.request(&mut ws, 2, json!({"type": "app.get"}), "app");
    assert_eq!(
        app["project"]["dir"],
        rig.dir.display().to_string(),
        "the project stays"
    );
    let made = fs::read_dir(&open_root).map_or(0, |d| d.count());
    assert_eq!(made, 0, "no working folder is left");
    assert_eq!(
        Setup::load(&rig.setup).0.last_project,
        None,
        "never the Setup's"
    );
    rig.finish();
}

crate::both!(
    revert_opens_the_saved_file_again,
    revert_waits_for_a_pending_save,
    a_folder_project_is_not_reverted,
    revert_says_its_unsaved_edits_were_discarded,
    revert_follows_a_save_as_in_flight,
    a_refused_revert_keeps_the_edits,
    a_refused_archive_opens_nothing,
);
