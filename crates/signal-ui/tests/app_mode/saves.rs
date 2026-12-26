//! Save and Save As, off the control thread.

use std::fs;
use std::path::PathBuf;

use serde_json::json;
use signal_project::archive;
use signal_ui::Edits;
use signal_ui::setup::Setup;

use super::common::{Options, Transport, copy_dir, rig, root};
use super::documents::{a_line_of, corrected_tone};
use super::{app_rig, commit, common, gain_in, gain_of, packed, wait_edited};

/// A folder project's Save As packs on a thread of its own (review
/// 2026-11-01, `control-and-realtime-cost`): `save_as_then` returns, and a
/// later step opens the new file and answers it.
fn a_folder_save_as_packs_off_the_control_thread(transport: Transport) {
    let source = std::env::temp_dir().join(format!(
        "signal-ui-app-saveas-thread-source-{transport:?}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&source);
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("project.toml"), corrected_tone()).unwrap();
    let mut rig = app_rig("signal-saveas-thread", transport, Some(&source));
    let (mut ws, _) = rig.client();
    let file = rig.setup.with_file_name("threaded.signal");
    let (answer, answered) = std::sync::mpsc::channel();
    rig.host().save_as_then(
        &file,
        Box::new(move |result| {
            let _ = answer.send(result);
        }),
    );
    assert!(rig.host().saving(), "packing on its thread");
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let result = loop {
        if let Ok(result) = answered.try_recv() {
            break result;
        }
        assert!(std::time::Instant::now() < until, "never answered");
        rig.pump();
    };
    assert_eq!(result, Ok(()));
    assert!(!rig.host().saving());
    let app = rig.request(&mut ws, 1, json!({"type": "app.get"}), "app");
    assert_eq!(app["project"]["file"], file.display().to_string());
}

/// Review of c24cf1e: a folder's Save As still packing when another
/// project opens is written and answered, and the project asked for opens
/// (the saved file is not opened first, nor played).
fn a_pending_folder_save_as_is_written_not_opened_by_an_open(transport: Transport) {
    let mut rig = app_rig("signal-saveas-then-open", transport, None);
    let other = packed(&rig, "other");
    let (mut ws, _) = rig.client();
    let file = rig.setup.with_file_name("pending.signal");
    let (answer, answered) = std::sync::mpsc::channel();
    rig.host().save_as_then(
        &file,
        Box::new(move |result| {
            let _ = answer.send(result);
        }),
    );
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": other.display().to_string(), "edits": "discard"}),
        "project",
    );
    assert_eq!(opened["file"], other.display().to_string());
    assert_eq!(answered.try_recv(), Ok(Ok(())), "the Save As was answered");
    assert!(file.is_file(), "and written");
    let app = rig.request(&mut ws, 2, json!({"type": "app.get"}), "app");
    assert_eq!(app["project"]["file"], other.display().to_string());
}

/// Review of 5b54fc5, 2: Save As of a folder project leaves the folder's
/// files as they are (they are the user's own); the new `.signal` file
/// opens with the corrections pending, for its own next Save.
fn save_as_of_a_folder_leaves_its_files(transport: Transport) {
    let source = std::env::temp_dir().join(format!(
        "signal-ui-app-saveas-corrected-source-{transport:?}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&source);
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("project.toml"), corrected_tone()).unwrap();
    let mut rig = app_rig("signal-saveas-corrected", transport, Some(&source));
    let before = fs::read_to_string(rig.dir.join("project.toml")).unwrap();
    let (mut ws, _) = rig.client();
    let file = rig.setup.with_file_name("copy.signal");
    rig.host().save_as(&file).unwrap();
    assert_eq!(
        fs::read_to_string(rig.dir.join("project.toml")).unwrap(),
        before,
        "the folder's project.toml is not written"
    );
    assert_eq!(
        a_line_of(&file),
        r#"a = { module = "std.osc", freq = 250000, shape = 1.0023 }"#
    );
    let app = rig.request(&mut ws, 1, json!({"type": "app.get"}), "app");
    assert_eq!(app["project"]["file"], file.display().to_string());
    let warnings = app["project"]["warnings"].to_string();
    assert!(
        warnings.contains("2 values will be written corrected on the next Save"),
        "{warnings}"
    );
    rig.finish();
    let _ = fs::remove_dir_all(&source);
}

/// Audit P2 (document-check-stall): the control thread never waits for the
/// display's comparison of a .signal project. While a comparison's result
/// is held (as a large project's would take long), steps go on: requests
/// are answered and the edit shows at once; released, its result counts.
fn steps_never_wait_for_a_document_comparison(transport: Transport) {
    let mut rig = app_rig("signal-held", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    rig.host().document().unwrap().hold_comparisons(true);
    commit(&mut rig, &mut ws, 2, 0.25);
    rig.wait(&mut ws, "edited", |got| {
        got.of("app")
            .filter(|a| a["project"]["edited"] == true)
            .cloned()
    });
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while rig.host().document().unwrap().comparisons_held() == 0 {
        assert!(std::time::Instant::now() < until, "no comparison started");
        rig.pump();
    }
    for id in 3..13 {
        let app = rig.request(&mut ws, id, json!({"type": "app.get"}), "app");
        assert_eq!(app["project"]["edited"], true);
    }
    let document = rig.host().document().unwrap();
    assert_eq!(document.comparisons_held(), 1, "no step waited for it");
    assert!(document.comparing());
    document.hold_comparisons(false);
    while rig.host().document().unwrap().comparing() {
        assert!(std::time::Instant::now() < until, "no result");
        rig.pump();
    }
    assert!(rig.host().project_shown().unwrap().edited);
    rig.request(&mut ws, 13, json!({"type": "project.save"}), "saved");
    assert!(!rig.host().project_status().unwrap().edited);
    rig.finish();
}

/// Audit (save-blocks-control): `project.save` packs and writes on a thread
/// of its own; while it is held (as a large project's would take long),
/// steps go on: other requests are answered and a commit is taken, and
/// `saved` comes when it is written. A Save while one runs is answered after
/// it, with the commit made meanwhile written.
fn steps_never_wait_for_a_save(transport: Transport) {
    let mut rig = app_rig("signal-save-held", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    commit(&mut rig, &mut ws, 2, 0.25);
    wait_edited(&mut rig, &mut ws);
    rig.host().document().unwrap().hold_saves(true);
    common::send(&mut ws, json!({"type": "project.save", "id": 3}));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while rig.host().document().unwrap().saves_held() == 0 {
        assert!(std::time::Instant::now() < until, "no save started");
        rig.pump();
    }
    for id in 4..14 {
        let app = rig.request(&mut ws, id, json!({"type": "app.get"}), "app");
        assert_eq!(app["project"]["edited"], true, "not written yet");
    }
    commit(&mut rig, &mut ws, 14, 0.75);
    common::send(&mut ws, json!({"type": "project.save", "id": 15}));
    rig.request(&mut ws, 16, json!({"type": "ping"}), "pong");
    let document = rig.host().document().unwrap();
    assert_eq!(document.saves_held(), 1, "no step waited for the save");
    assert!(document.saving());
    assert!(gain_of(&file).contains("gain = 0.5"), "not written yet");
    document.hold_saves(false);
    let first = rig.reply(&mut ws, 3, "saved");
    assert_eq!(first["file"], file.display().to_string());
    rig.reply(&mut ws, 15, "saved");
    assert!(gain_of(&file).contains("gain = 0.75"), "the later Save's");
    assert!(!rig.host().project_status().unwrap().edited);
    rig.finish();
}

/// Each save is answered with the file it wrote: the page's Save of the
/// file, then the window's Save As of another file asked while it runs,
/// both finished by opening another project; the first is told its file,
/// not the one the project has by then.
fn a_save_is_answered_with_the_file_it_wrote(transport: Transport) {
    let mut rig = app_rig("signal-save-file", transport, None);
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
    wait_edited(&mut rig, &mut ws);
    rig.host().document().unwrap().hold_saves(true);
    common::send(&mut ws, json!({"type": "project.save", "id": 3}));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while rig.host().document().unwrap().saves_held() == 0 {
        assert!(std::time::Instant::now() < until, "no save started");
        rig.pump();
    }
    let (answer, answered) = std::sync::mpsc::channel();
    rig.host().save_as_then(
        &other,
        Box::new(move |result| {
            let _ = answer.send(result);
        }),
    );
    let release = rig.host().document().unwrap().save_releaser();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        release();
    });
    let folder = rig.dir.clone();
    rig.host().open_project(&folder, Edits::Discard).unwrap();
    releaser.join().unwrap();
    assert_eq!(answered.try_recv(), Ok(Ok(())), "the Save As, answered");
    let saved = rig.reply(&mut ws, 3, "saved");
    assert_eq!(
        saved["file"],
        file.display().to_string(),
        "the file it wrote"
    );
    assert!(gain_of(&file).contains("gain = 0.25"));
    assert!(gain_of(&other).contains("gain = 0.25"));
    rig.finish();
}

/// A failed `project.save` (the file's folder made read-only while it
/// runs) is answered `not-saved` when it fails, and is the window's message.
fn a_failed_save_is_answered_when_it_fails(transport: Transport) {
    let mut rig = app_rig("signal-save-fails", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    commit(&mut rig, &mut ws, 2, 0.25);
    wait_edited(&mut rig, &mut ws);
    let Some(read_only) = common::ReadOnly::new(file.parent().unwrap()) else {
        // Run as root: a read-only folder is still writable.
        return rig.finish();
    };
    common::send(&mut ws, json!({"type": "project.save", "id": 3}));
    let failed = rig.reply(&mut ws, 3, "error");
    drop(read_only);
    assert_eq!(failed["code"], "not-saved");
    let message = failed["message"].as_str().unwrap();
    assert!(message.contains("was not saved"), "{message}");
    let app = rig.request(&mut ws, 4, json!({"type": "app.get"}), "app");
    assert_eq!(app["message"], message);
    assert_eq!(app["project"]["edited"], true);
    rig.finish();
}

/// Save, then close at once (the window's Save, then Quit): close waits for
/// the save, which is answered, and removes the folder it saved.
fn close_waits_for_a_save(transport: Transport) {
    let mut rig = app_rig("signal-save-close", transport, None);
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
    rig.pump();
    assert!(answered.try_recv().is_err(), "not answered while held");
    let release = rig.host().document().unwrap().save_releaser();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        release();
    });
    let messages = rig.host().close(None, false);
    releaser.join().unwrap();
    assert_eq!(answered.try_recv(), Ok(Ok(())), "answered by the close");
    assert!(
        !messages.iter().any(|m| m.contains("are kept")),
        "{messages:?}"
    );
    assert!(!working.exists(), "saved: removed");
    assert!(gain_of(&file).contains("gain = 0.25"));
    rig.finish();
}

/// AC20: Save in the prompt writes the edits before the other project opens.
fn opening_another_project_can_save_first(transport: Transport) {
    let mut rig = app_rig("signal-save-first", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    commit(&mut rig, &mut ws, 2, 0.75);
    let folder = rig.dir.clone();
    rig.host().open_project(&folder, Edits::Save).unwrap();
    assert!(gain_of(&file).contains("gain = 0.75"));
    assert!(!working.exists());
    assert_eq!(Setup::load(&rig.setup).0.last_project, Some(folder));
    rig.finish();
}

/// auditor-1-reopen-save-stale (AC20): reopening the open .signal file with
/// Save opens what was saved, so the next Save keeps the edit.
fn reopening_the_same_file_with_save_keeps_the_edit(transport: Transport) {
    let mut rig = app_rig("signal-reopen-save", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    commit(&mut rig, &mut ws, 2, 0.75);
    rig.host().open_project(&file, Edits::Save).unwrap();
    let status = rig.host().project_status().unwrap();
    assert_eq!(status.file.as_deref(), Some(file.as_path()));
    assert!(!status.edited);
    assert!(
        gain_in(&status.dir).contains("gain = 0.75"),
        "the reopened copy has the edit"
    );
    assert!(gain_of(&file).contains("gain = 0.75"));
    rig.host().save_document().unwrap();
    assert!(
        gain_of(&file).contains("gain = 0.75"),
        "the next Save keeps it"
    );
    assert!(gain_in(&status.dir).contains("gain = 0.75"));
    rig.finish();
}

/// AC19: Save As of a folder project writes the file and opens it from
/// then on; the folder is left as it is. Save then writes the file, and
/// Save As of a .signal project moves it to the new file.
fn save_as_writes_the_file_and_leaves_the_folder(transport: Transport) {
    let mut rig = app_rig("signal-save-as", transport, None);
    let folder = rig.dir.clone();
    let before = fs::read(folder.join("project.toml")).unwrap();
    let file = rig.setup.with_file_name("tone.signal");
    let (mut ws, _) = rig.client();
    rig.host().save_as(&file).unwrap();
    let status = rig.host().project_status().unwrap();
    assert_eq!(status.file.as_deref(), Some(file.as_path()));
    assert!(!status.edited);
    assert_ne!(status.dir, folder, "a working folder of its own");
    assert_eq!(Setup::load(&rig.setup).0.last_project, Some(file.clone()));

    commit(&mut rig, &mut ws, 1, 0.25);
    assert!(rig.host().project_status().unwrap().edited);
    rig.host().save_document().unwrap();
    assert!(
        gain_of(&file).contains("gain = 0.25"),
        "the next Save writes there"
    );
    assert_eq!(
        fs::read(folder.join("project.toml")).unwrap(),
        before,
        "the folder is left as it was"
    );

    let copy = rig.setup.with_file_name("copy.signal");
    commit(&mut rig, &mut ws, 2, 0.125);
    rig.host().save_as(&copy).unwrap();
    let status = rig.host().project_status().unwrap();
    assert_eq!(status.file.as_deref(), Some(copy.as_path()));
    assert!(!status.edited);
    assert!(gain_of(&copy).contains("gain = 0.125"));
    assert!(
        gain_of(&file).contains("gain = 0.25"),
        "the old file is left"
    );
    assert_eq!(Setup::load(&rig.setup).0.last_project, Some(copy));
    rig.finish();
}

/// A project linked into a `.signal` project from its file's folder: it is
/// offered from there, and Save writes a file that holds it (the audit of
/// 2026-12-15: neither Save nor Save As could).
#[test]
fn a_document_that_links_a_project_saves_it() {
    let mut rig = app_rig("signal-links", Transport::Local, None);
    let file = packed(&rig, "tone");
    let beside = file.with_file_name("bass");
    fs::create_dir_all(&beside).unwrap();
    fs::copy(rig.dir.join("project.toml"), beside.join("project.toml")).unwrap();
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    let listed = rig.request(
        &mut ws,
        2,
        json!({"type": "slot.projects"}),
        "slot.projects",
    );
    let load = listed["projects"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["load"].as_str())
        .find(|load| load.ends_with("/bass"))
        .expect("the file's neighbour is offered")
        .to_owned();
    let toml = working.join("project.toml");
    let text = fs::read_to_string(&toml).unwrap();
    let linked = text.replacen(
        "[instances]\n",
        &format!("[instances]\nbass = {{ slot = {{}}, load = \"{load}\" }}\n"),
        1,
    );
    assert_ne!(text, linked);
    fs::write(&toml, linked).unwrap();
    rig.host().save_document().unwrap();
    assert!(!rig.host().project_status().unwrap().edited);
    let out = file.with_file_name("out");
    archive::unpack(&fs::read(&file).unwrap(), &out).unwrap();
    assert!(out.join("includes/bass/project.toml").is_file());
    rig.finish();
}

/// AC15, AC20: closing removes the working folder unless it is edited and
/// the edits were not let go (an unanswered prompt): then it is kept.
fn closing_keeps_an_edited_working_folder(transport: Transport) {
    for discard in [false, true] {
        let mut rig = app_rig(&format!("signal-close-{discard}"), transport, None);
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
        let messages = rig.host().close(None, discard);
        assert_eq!(working.exists(), !discard, "discard {discard}");
        if !discard {
            assert!(
                messages
                    .iter()
                    .any(|m| m.contains("unsaved edits of tone are kept")),
                "{messages:?}"
            );
            assert!(
                gain_in(&working).contains("gain = 0.25"),
                "the edits are there"
            );
            // The next Signal opens the file with them.
            let mut next = app_rig("signal-close-next", transport, None);
            let root = working.parent().unwrap().to_owned();
            next.host().set_open_root(root);
            next.host().open_project(&file, Edits::Ask).unwrap();
            let status = next.host().project_status().unwrap();
            assert_eq!(
                (status.dir.as_path(), status.edited),
                (working.as_path(), true)
            );
            next.finish();
        }
        rig.finish();
    }
    // Not edited: closing removes it.
    let mut rig = app_rig("signal-close-clean", transport, None);
    let file = packed(&rig, "tone");
    rig.host().open_project(&file, Edits::Ask).unwrap();
    let working = rig.host().project_status().unwrap().dir;
    assert!(working.is_dir());
    rig.host().close(None, false);
    assert!(!working.exists());
    rig.finish();
}

/// M2.8-12 AC22 (auditor-1-browser-open): `signal ui` started from a
/// .signal file reopens it from the file when its Setup field names it,
/// and refuses every other path, as the security note requires.
fn signal_ui_reopens_only_the_project_it_serves(transport: Transport) {
    let mut rig = rig(
        "reopen",
        Options {
            transport,
            packed: true,
            ..Options::default()
        },
    );
    let source = rig.setup.with_file_name("project.signal");
    let first = rig.dir.clone();
    let (mut ws, _) = rig.client();
    commit(&mut rig, &mut ws, 1, 0.25);
    assert!(
        gain_in(&first).contains("gain = 0.25"),
        "edited in the temporary copy"
    );
    let reopened = rig.request(
        &mut ws,
        2,
        json!({"type": "project.open", "path": source.display().to_string()}),
        "project",
    );
    assert_eq!(reopened["loads"], true, "{reopened}");
    assert_eq!(reopened["file"], source.display().to_string());
    let again = PathBuf::from(reopened["dir"].as_str().unwrap());
    assert_ne!(again, first, "a fresh unpack");
    assert!(!first.exists(), "the previous copy is removed");
    assert!(
        gain_in(&again).contains("gain = 0.5"),
        "the file's value again"
    );
    let described = rig.request(&mut ws, 3, json!({"type": "describe"}), "describe");
    assert_eq!(described["playing"], true, "playing again");

    let other = rig.setup.with_file_name("other.signal");
    fs::copy(&source, &other).unwrap();
    for (id, path) in [(4, other.display().to_string()), (5, "/tmp".to_owned())] {
        let refused = rig.request(
            &mut ws,
            id,
            json!({"type": "project.open", "path": path}),
            "error",
        );
        assert_eq!(refused["code"], "not-allowed", "{path}");
    }
    rig.finish();

    let mut recording = common::rig(
        "reopen-recording",
        Options {
            transport,
            packed: true,
            recording: true,
            ..Options::default()
        },
    );
    let source = recording.setup.with_file_name("project.signal");
    let (mut ws, _) = recording.client();
    let refused = recording.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": source.display().to_string()}),
        "error",
    );
    assert_eq!(refused["code"], "recording");
    recording.finish();
}

/// Second-opinion review of M2.8-12: a folder named `*.signal` is opened as
/// the folder it is, not read as an archive.
fn a_folder_named_like_a_signal_file_opens_as_a_folder(transport: Transport) {
    let mut rig = app_rig("dotsignal", transport, None);
    let folder = rig.dir.parent().unwrap().join("kick.signal");
    copy_dir(&root().join("projects/kick"), &folder);
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": folder.display().to_string()}),
        "project",
    );
    assert_eq!(opened["loads"], true, "{opened}");
    assert_eq!(
        opened["dir"],
        folder.display().to_string(),
        "the folder itself, no working copy"
    );
    rig.finish();
    let _ = fs::remove_dir_all(&folder);
}

crate::both!(
    save_as_of_a_folder_leaves_its_files,
    a_folder_save_as_packs_off_the_control_thread,
    a_pending_folder_save_as_is_written_not_opened_by_an_open,
    steps_never_wait_for_a_document_comparison,
    steps_never_wait_for_a_save,
    a_save_is_answered_with_the_file_it_wrote,
    a_failed_save_is_answered_when_it_fails,
    close_waits_for_a_save,
    opening_another_project_can_save_first,
    reopening_the_same_file_with_save_keeps_the_edit,
    save_as_writes_the_file_and_leaves_the_folder,
    closing_keeps_an_edited_working_folder,
    signal_ui_reopens_only_the_project_it_serves,
    a_folder_named_like_a_signal_file_opens_as_a_folder,
);
