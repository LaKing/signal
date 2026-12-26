//! Requests that wait for another writer's lock (ADR 0048), and those of
//! another opening (ADR 0049).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use signal_ui::Edits;

use super::common::{Rig, Transport};
use super::documents::{a_line_of, corrected_tone};
use super::{app_rig, commit, common, gain_in, gain_of, packed, wait_edited};

/// External review (Codex), item 1 (ADR 0048): a
/// commit waiting for another writer's lock is not run on a project the
/// window opened meanwhile (the menu's Open, which comes to the host
/// directly): it is refused (`project-changed`) once the lock is free, and
/// neither project's file is written. A client's `project.open` sent after
/// the commit waits behind it instead (ADR 0048).
fn a_request_waiting_for_the_lock_is_not_run_on_another_project(transport: Transport) {
    let mut rig = app_rig("stale-lock", transport, None);
    let other = rig.dir.parent().unwrap().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("project.toml"), common::TONE).unwrap();
    let (mut ws, _) = rig.client();
    let lock = signal_project::transaction::ProjectLock::acquire(&rig.dir).unwrap();
    common::send(
        &mut ws,
        json!({"type": "commit", "address": "/out.gain", "value": 0.25, "id": 1}),
    );
    common::send(
        &mut ws,
        json!({"type": "project.open", "path": other.display().to_string(), "id": 3}),
    );
    no_reply(&mut rig, &mut ws, 200, &[1, 3]);
    rig.request(&mut ws, 2, json!({"type": "ping"}), "pong");
    rig.host()
        .open_project(&other, signal_ui::Edits::Discard)
        .unwrap();
    drop(lock);
    let refused = rig.reply(&mut ws, 1, "error");
    assert_eq!(refused["code"], "project-changed", "{refused}");
    let refused = rig.reply(&mut ws, 3, "error");
    assert_eq!(refused["code"], "project-changed", "{refused}");
    assert_eq!(
        fs::read_to_string(rig.dir.join("project.toml")).unwrap(),
        common::TONE
    );
    assert_eq!(
        fs::read_to_string(other.join("project.toml")).unwrap(),
        common::TONE
    );
    rig.finish();
    let _ = fs::remove_dir_all(&other);
}

/// External review (A, ADR 0049): a delayed edit is never written into
/// another project. A commit naming the generation (or the `projectId`) of
/// the project open when its edit began is refused (`project-changed`)
/// once another project is open (A then B), and once the same project is
/// opened again (A, B, A: a new generation); nothing is written. A commit
/// naming the generation open now, or naming none (MCP, the CLI), writes
/// the open project.
fn a_delayed_commit_is_never_written_into_another_project(transport: Transport) {
    let mut rig = app_rig("delayed-commit", transport, None);
    let a = rig.dir.clone();
    let b = rig.dir.parent().unwrap().join("b");
    fs::create_dir_all(&b).unwrap();
    fs::write(b.join("project.toml"), common::TONE).unwrap();
    let (mut ws, _) = rig.client();
    let first = rig.request(&mut ws, 1, json!({"type": "graph"}), "graph");
    let first_generation = first["generation"].as_u64().unwrap();
    let first_id = first["projectId"].clone();
    let described = rig.request(&mut ws, 2, json!({"type": "describe"}), "describe");
    assert_eq!(described["generation"], first_generation);
    let open = |rig: &mut Rig, ws: &mut common::Ws, id: u64, dir: &Path| {
        rig.request(
            ws,
            id,
            json!({"type": "project.open", "path": dir.display().to_string()}),
            "project",
        );
        let graph = rig.request(ws, id + 1, json!({"type": "graph"}), "graph");
        graph["generation"].as_u64().unwrap()
    };
    let commit = |value: f64, extra: Value| {
        let mut message = json!({"type": "commit", "address": "/out.gain", "value": value});
        for (key, value) in extra.as_object().unwrap() {
            message[key] = value.clone();
        }
        message
    };
    // A, then B: A's pending commit, by generation or by id.
    let b_generation = open(&mut rig, &mut ws, 3, &b);
    assert_ne!(b_generation, first_generation);
    for (id, extra) in [
        (5, json!({"generation": first_generation})),
        (6, json!({"projectId": first_id})),
    ] {
        let refused = rig.request(&mut ws, id, commit(0.25, extra), "error");
        assert_eq!(refused["code"], "project-changed", "{refused}");
    }
    assert_eq!(
        fs::read_to_string(b.join("project.toml")).unwrap(),
        common::TONE
    );
    assert_eq!(
        fs::read_to_string(a.join("project.toml")).unwrap(),
        common::TONE
    );
    // A again: the first opening's commit is still refused.
    let again = open(&mut rig, &mut ws, 7, &a);
    assert_ne!(again, first_generation);
    let refused = rig.request(
        &mut ws,
        9,
        commit(0.25, json!({"generation": first_generation})),
        "error",
    );
    assert_eq!(refused["code"], "project-changed", "{refused}");
    assert_eq!(
        fs::read_to_string(a.join("project.toml")).unwrap(),
        common::TONE
    );
    // Now's generation, or none: the open project is written.
    rig.request(
        &mut ws,
        10,
        commit(0.25, json!({"generation": again})),
        "committed",
    );
    assert!(gain_in(&a).contains("gain = 0.25"), "{}", gain_in(&a));
    rig.request(&mut ws, 11, commit(0.3, json!({})), "committed");
    assert!(gain_in(&a).contains("gain = 0.3"), "{}", gain_in(&a));
    assert_eq!(
        fs::read_to_string(b.join("project.toml")).unwrap(),
        common::TONE
    );
    rig.finish();
    let _ = fs::remove_dir_all(&b);
}

/// Second review of batch 2, item 2 (ADR 0048 item 5): the window's
/// Save-then-Open while a commit waits for another writer's lock saves
/// nothing and opens nothing (the queued commit would be left out of the
/// saved file, then refused as another project's); asked, the waiting
/// write counts as an edit. Once the lock is free the commit is written,
/// and the Save-then-Open saves it.
fn save_then_open_waits_for_the_queued_writes(transport: Transport) {
    let mut rig = app_rig("save-open-queued", transport, None);
    let file = packed(&rig, "tone");
    let other = rig.dir.parent().unwrap().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("project.toml"), common::TONE).unwrap();
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    let lock = signal_project::transaction::ProjectLock::acquire(&working).unwrap();
    common::send(
        &mut ws,
        json!({"type": "commit", "address": "/out.gain", "value": 0.3, "id": 2}),
    );
    no_reply(&mut rig, &mut ws, 100, &[2]);
    let asked = rig.host().open_project(&other, Edits::Ask).unwrap_err();
    assert!(asked.contains("Save changes"), "{asked}");
    let refused = rig.host().open_project(&other, Edits::Save).unwrap_err();
    assert!(refused.contains("not saved"), "{refused}");
    assert!(gain_of(&file).contains("gain = 0.5"), "nothing saved");
    drop(lock);
    rig.reply(&mut ws, 2, "committed");
    rig.host().open_project(&other, Edits::Save).unwrap();
    assert!(gain_of(&file).contains("gain = 0.3"), "{}", gain_of(&file));
    rig.finish();
    let _ = fs::remove_dir_all(&other);
}

/// Second review of batch 2, item 3 (ADR 0049): `project.revert` and
/// `project.open` carrying a generation of an earlier opening are refused
/// (`project-changed`): a stale page neither reverts the new opening's
/// edits away nor switches it; without one they mean the open project.
fn a_stale_revert_or_open_is_refused(transport: Transport) {
    let mut rig = app_rig("stale-revert", transport, None);
    let file = packed(&rig, "tone");
    let other = rig.dir.parent().unwrap().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("project.toml"), common::TONE).unwrap();
    let (mut ws, _) = rig.client();
    let stale = rig.request(&mut ws, 1, json!({"type": "graph"}), "graph")["generation"].clone();
    let opened = rig.request(
        &mut ws,
        2,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    commit(&mut rig, &mut ws, 3, 0.3);
    wait_edited(&mut rig, &mut ws);
    let refused = rig.request(
        &mut ws,
        4,
        json!({"type": "project.revert", "generation": stale}),
        "error",
    );
    assert_eq!(refused["code"], "project-changed", "{refused}");
    assert!(gain_in(&working).contains("gain = 0.3"), "not reverted");
    let refused = rig.request(
        &mut ws,
        5,
        json!({"type": "project.open", "path": other.display().to_string(), "unsaved": "discard", "generation": stale}),
        "error",
    );
    assert_eq!(refused["code"], "project-changed", "{refused}");
    let app = rig.request(&mut ws, 6, json!({"type": "app.get"}), "app");
    assert_eq!(app["project"]["dir"], working.display().to_string());
    let now = app["generation"].clone();
    rig.request(
        &mut ws,
        7,
        json!({"type": "project.revert", "generation": now}),
        "project",
    );
    let app = rig.request(&mut ws, 8, json!({"type": "app.get"}), "app");
    let reverted = PathBuf::from(app["project"]["dir"].as_str().unwrap());
    assert!(gain_in(&reverted).contains("gain = 0.5"), "reverted");
    rig.finish();
    let _ = fs::remove_dir_all(&other);
}

/// Second review of batch 2, item 5: a request naming no project, sent
/// after a `project.open` that waits behind the writer lock, means the
/// project open when it runs (the new one), not the one open when it was
/// queued; one naming the old opening is refused.
fn a_request_after_a_queued_open_means_the_project_then_open(transport: Transport) {
    let mut rig = app_rig("after-queued-open", transport, None);
    let a = rig.dir.clone();
    let b = rig.dir.parent().unwrap().join("b");
    fs::create_dir_all(&b).unwrap();
    fs::write(b.join("project.toml"), common::TONE).unwrap();
    let (mut ws, _) = rig.client();
    let old = rig.request(&mut ws, 1, json!({"type": "graph"}), "graph")["generation"].clone();
    let lock = signal_project::transaction::ProjectLock::acquire(&a).unwrap();
    for message in [
        json!({"type": "commit", "address": "/out.gain", "value": 0.2, "id": 2}),
        json!({"type": "project.open", "path": b.display().to_string(), "id": 3}),
        json!({"type": "commit", "address": "/out.gain", "value": 0.25, "id": 4}),
        json!({"type": "commit", "address": "/out.gain", "value": 0.35, "id": 5, "generation": old}),
    ] {
        common::send(&mut ws, message);
    }
    no_reply(&mut rig, &mut ws, 100, &[2, 3, 4, 5]);
    drop(lock);
    rig.reply(&mut ws, 2, "committed");
    rig.reply(&mut ws, 3, "project");
    rig.reply(&mut ws, 4, "committed");
    let refused = rig.reply(&mut ws, 5, "error");
    assert_eq!(refused["code"], "project-changed", "{refused}");
    assert!(gain_in(&a).contains("gain = 0.2"), "{}", gain_in(&a));
    assert!(gain_in(&b).contains("gain = 0.25"), "{}", gain_in(&b));
    rig.finish();
    let _ = fs::remove_dir_all(&b);
}

/// Review 2026-11-01 (host-queue-and-restart-edges): only queued file
/// writes are edits at an Open. A `.signal` project whose commit failed
/// (the lock held past the wait) is not edited; a live edit queued behind
/// the `project.open` does not make the open refuse with `edited`.
fn a_queued_live_edit_is_no_edit_at_an_open(transport: Transport) {
    let mut rig = app_rig("live-behind-open", transport, None);
    let file = packed(&rig, "tone");
    let b = rig.dir.parent().unwrap().join("b");
    fs::create_dir_all(&b).unwrap();
    fs::write(b.join("project.toml"), common::TONE).unwrap();
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    rig.host()
        .set_lock_wait(std::time::Duration::from_millis(200));
    let lock = signal_project::transaction::ProjectLock::acquire(&working).unwrap();
    for message in [
        json!({"type": "commit", "address": "/out.gain", "value": 0.05, "id": 2}),
        json!({"type": "project.open", "path": b.display().to_string(), "id": 3}),
        json!({"type": "set", "address": "/out.gain", "value": 0.05, "id": 4}),
    ] {
        common::send(&mut ws, message);
    }
    let failed = rig.reply(&mut ws, 2, "error");
    assert_eq!(failed["code"], "write-failed", "{failed}");
    let project = rig.reply(&mut ws, 3, "project");
    assert_eq!(project["dir"], b.display().to_string(), "{project}");
    // Run on the project open then (stopped: nothing plays).
    let set = rig.reply(&mut ws, 4, "error");
    assert_eq!(set["code"], "not-playing", "{set}");
    drop(lock);
    rig.finish();
    let _ = fs::remove_dir_all(&b);
}

/// Review 2026-11-01 (adr-0049-unnamed-writes): the page's delayed writes
/// name the opening their edit began in, and the host refuses them after
/// another opening even when every file is byte for byte the same (the
/// `base` hashes match): a pattern, a panel, a patch and a move of project A
/// sent once B, an identical copy, is open write nothing; named with B's
/// generation they write.
fn delayed_writes_of_another_opening_are_refused_with_identical_files(transport: Transport) {
    const PROJECT: &str = "schema_version = 1\n\n[project]\nname = \"melody\"\nsample_rate = 48000\nseed = 1\n\n[instances]\nclock = { module = \"std.transport\", bpm = 120 }\nseq = { module = \"std.note_seq\", pattern = \"melody\" }\nosc = { module = \"std.sine_osc\" }\nout = { module = \"std.audio_out\", gain = 0.05 }\n\n[wiring]\nconnections = [\n  { from = \"clock.tick\", to = \"seq.tick\" },\n  { from = \"seq.hz\", to = \"osc.freq\" },\n  { from = \"osc.out\", to = \"out.l\" },\n  { from = \"osc.out\", to = \"out.r\" },\n]\n";
    const MELODY: &str = "schema_version = 1\nkind = \"notes\"\nlength = 4\nnotes = [\n  { key = 60, start = 0, length = 1, velocity = 1 },\n]\n";
    let mut rig = app_rig("stale-writes", transport, None);
    let root_dir = rig.dir.parent().unwrap().to_owned();
    let (a, b) = (root_dir.join("a"), root_dir.join("b"));
    for dir in [&a, &b] {
        fs::create_dir_all(dir.join("patterns")).unwrap();
        fs::write(dir.join("project.toml"), PROJECT).unwrap();
        fs::write(dir.join("patterns/melody.toml"), MELODY).unwrap();
    }
    let (mut ws, _) = rig.client();
    let open = |rig: &mut Rig, ws: &mut common::Ws, id: u64, dir: &Path| {
        rig.request(
            ws,
            id,
            json!({"type": "project.open", "path": dir.display().to_string()}),
            "project",
        );
        rig.request(ws, id + 1, json!({"type": "graph"}), "graph")
    };
    let graph_a = open(&mut rig, &mut ws, 1, &a);
    let stale = graph_a["generation"].clone();
    let base = graph_a["files"][""].clone();
    let melody_base = signal_ui::panel_write::sha256_hex(MELODY.as_bytes());
    let graph_b = open(&mut rig, &mut ws, 3, &b);
    let now = graph_b["generation"].clone();
    assert_ne!(stale, now);
    assert_eq!(graph_b["files"][""], base, "identical files");
    let edited = MELODY.replace("key = 60", "key = 62");
    let html = "\n  <div class=\"signal-cards\"></div>\n";
    let messages = |generation: &Value| {
        [
            json!({"type": "pattern.write", "name": "melody", "text": edited, "base": melody_base, "generation": generation}),
            json!({"type": "panel.write", "file": "main.html", "html": html, "base": null, "generation": generation}),
            json!({"type": "patch", "level": "", "base": base, "ops": [{"op": "instance.add", "name": "lfo", "module": "std.sine_osc"}], "generation": generation}),
            json!({"type": "schematic.move", "level": "", "instance": "osc", "x": 10, "y": 20, "generation": generation}),
        ]
    };
    for (n, message) in messages(&stale).into_iter().enumerate() {
        let refused = rig.request(&mut ws, 10 + n as u64, message.clone(), "error");
        assert_eq!(refused["code"], "project-changed", "{message}");
    }
    assert_eq!(fs::read_to_string(b.join("project.toml")).unwrap(), PROJECT);
    assert_eq!(
        fs::read_to_string(b.join("patterns/melody.toml")).unwrap(),
        MELODY
    );
    assert!(!b.join("ui").exists(), "no panel, no positions written");
    for (n, message) in messages(&now).into_iter().enumerate() {
        let id = 20 + n as u64;
        common::send(&mut ws, with_id(&message, id));
        let reply = rig.wait(&mut ws, "the reply", |got| {
            got.json()
                .filter(|v| v.get("id") == Some(&json!(id)))
                .cloned()
        });
        assert_ne!(reply["type"], "error", "{message}: {reply}");
    }
    assert!(
        fs::read_to_string(b.join("patterns/melody.toml"))
            .unwrap()
            .contains("key = 62")
    );
    rig.finish();
    let _ = fs::remove_dir_all(&a);
    let _ = fs::remove_dir_all(&b);
}

/// Review 2026-11-01 (queued-writes-lost-at-exit), the operator's policy:
/// at exit the requests queued behind another writer's lock are written if
/// it comes free within a bounded wait; each one still waiting then gets an
/// explicit outcome (a client's `shutting-down`, the window's layout write
/// and Save an `Err`) and the exit reports how many. Native writes,
/// protocol commits and queued Saves, under lock contention.
fn queued_writes_get_an_outcome_at_exit(transport: Transport) {
    // Held through the exit: nothing written, everyone told.
    let mut rig = app_rig("exit-held", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    let lock = signal_project::transaction::ProjectLock::acquire(&working).unwrap();
    common::send(
        &mut ws,
        json!({"type": "commit", "address": "/out.gain", "value": 0.05, "id": 2}),
    );
    // Queued behind it: an open, never run at exit (it would replace the
    // project being closed).
    common::send(
        &mut ws,
        json!({"type": "project.open", "path": rig.dir.display().to_string(), "id": 3}),
    );
    no_reply(&mut rig, &mut ws, 100, &[2, 3]);
    let (told, outcomes) = std::sync::mpsc::channel();
    let windows = told.clone();
    rig.host().write_windows_then(
        &working,
        Box::new(|text: &str| Ok(format!("{text}# exit\n"))),
        Box::new(move |result| {
            let _ = windows.send(("windows", result));
        }),
    );
    rig.host().save_document_then(Box::new(move |result| {
        let _ = told.send(("save", result));
    }));
    assert!(outcomes.try_recv().is_err(), "both wait for the lock");
    let started = Instant::now();
    let said = rig.host().close(None, true);
    assert!(started.elapsed() < Duration::from_secs(5), "a bounded wait");
    drop(lock);
    let mut got: Vec<(&str, Result<(), String>)> = outcomes.try_iter().collect();
    got.sort_by_key(|(what, _)| *what);
    assert_eq!(got.len(), 2, "{got:?}");
    for (what, result) in &got {
        let error = result.as_ref().unwrap_err();
        assert!(error.contains("shutting down"), "{what}: {error}");
    }
    // The open is answered first (before the writes are waited for).
    let refused = rig.reply(&mut ws, 3, "error");
    assert_eq!(refused["code"], "shutting-down", "{refused}");
    let refused = rig.reply(&mut ws, 2, "error");
    assert_eq!(refused["code"], "shutting-down", "{refused}");
    assert!(
        said.iter()
            .any(|m| m.contains("4 request(s)") && m.contains("shutting down")),
        "{said:?}"
    );
    assert!(gain_of(&file).contains("gain = 0.5"), "{}", gain_of(&file));
    rig.finish();

    // Released during the wait: the queued commit and layout are written.
    let mut rig = app_rig("exit-released", transport, None);
    let dir = rig.dir.clone();
    let (mut ws, _) = rig.client();
    let (held, release) = std::sync::mpsc::channel::<()>();
    let (taken, is_taken) = std::sync::mpsc::channel::<()>();
    let locked = dir.clone();
    let holder = std::thread::spawn(move || {
        let lock = signal_project::transaction::ProjectLock::acquire(&locked).unwrap();
        let _ = taken.send(());
        let _ = release.recv();
        std::thread::sleep(Duration::from_millis(300));
        drop(lock);
    });
    is_taken.recv().unwrap();
    common::send(
        &mut ws,
        json!({"type": "commit", "address": "/out.gain", "value": 0.05, "id": 2}),
    );
    no_reply(&mut rig, &mut ws, 100, &[2]);
    let _ = held.send(());
    let said = rig.host().close(None, true);
    holder.join().unwrap();
    rig.reply(&mut ws, 2, "committed");
    assert!(gain_in(&dir).contains("gain = 0.05"), "{}", gain_in(&dir));
    assert!(
        !said.iter().any(|m| m.contains("shutting down")),
        "{said:?}"
    );
    rig.finish();
}

fn with_id(message: &Value, id: u64) -> Value {
    let mut message = message.clone();
    message["id"] = json!(id);
    message
}

/// Steps for `ms`, asserting that `ws` receives no reply to `ids`.
fn no_reply(rig: &mut Rig, ws: &mut common::Ws, ms: u64, ids: &[u64]) {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    while std::time::Instant::now() < until {
        rig.pump();
        while let Some(got) = common::receive(ws) {
            if let Some(v) = got.json() {
                assert!(
                    !ids.iter().any(|id| v.get("id") == Some(&json!(id))),
                    "answered while the lock is held: {v}"
                );
            }
        }
    }
}

/// Second review of the lock queue, item 2 (ADR 0048): a Save asked after a
/// commit that waits for another writer's lock waits behind it, so the
/// saved `.signal` file holds the commit.
fn a_save_waits_for_the_writes_queued_before_it(transport: Transport) {
    let mut rig = app_rig("save-behind", transport, None);
    let file = packed(&rig, "tone");
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    let lock = signal_project::transaction::ProjectLock::acquire(&working).unwrap();
    common::send(
        &mut ws,
        json!({"type": "commit", "address": "/out.gain", "value": 0.3, "id": 2}),
    );
    common::send(&mut ws, json!({"type": "project.save", "id": 3}));
    no_reply(&mut rig, &mut ws, 200, &[2, 3]);
    rig.request(&mut ws, 4, json!({"type": "ping"}), "pong");
    drop(lock);
    rig.reply(&mut ws, 2, "committed");
    rig.reply(&mut ws, 3, "saved");
    assert!(gain_of(&file).contains("gain = 0.3"), "{}", gain_of(&file));
    rig.finish();
}

/// Host refactor, inconsistency 1: the waiting Save As (`save_as`) is
/// refused while requests wait for the writer lock, as `save_document` is,
/// and writes nothing later; once they are written it saves. Outside app
/// mode every Save is refused alike (inconsistency 3).
fn a_waiting_save_as_is_refused_while_writes_wait(transport: Transport) {
    let mut rig = app_rig("save-as-behind", transport, None);
    let file = packed(&rig, "tone");
    let copy = rig.setup.with_file_name("copy.signal");
    let _ = fs::remove_file(&copy);
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    let lock = signal_project::transaction::ProjectLock::acquire(&working).unwrap();
    common::send(
        &mut ws,
        json!({"type": "commit", "address": "/out.gain", "value": 0.05, "id": 2}),
    );
    no_reply(&mut rig, &mut ws, 200, &[2]);
    let refused = rig.host().save_as(&copy).unwrap_err();
    assert!(refused.contains("wait for another writer"), "{refused}");
    no_reply(&mut rig, &mut ws, 200, &[2]);
    assert!(!copy.exists(), "nothing saved, now or later");
    drop(lock);
    rig.reply(&mut ws, 2, "committed");
    rig.pump();
    assert!(!copy.exists(), "the refused Save As never runs");
    rig.host().save_as(&copy).unwrap();
    assert!(gain_of(&copy).contains("gain = 0.05"), "{}", gain_of(&copy));
    let _ = fs::remove_file(&copy);
    rig.finish();
}

/// Second review of the lock queue, item 2 (ADR 0048): a Save whose
/// corrections meet another writer's lock is not made without them: the
/// waiting Save (`save_document`) fails and writes nothing; the window's
/// Save waits in the queue and, once the lock is free, writes the
/// corrections and saves.
fn a_save_whose_corrections_meet_a_held_lock_waits_or_fails(transport: Transport) {
    let mut rig = app_rig("save-corrections-lock", transport, None);
    fs::write(rig.dir.join("project.toml"), corrected_tone()).unwrap();
    let file = packed(&rig, "tone");
    let original = a_line_of(&file);
    let (mut ws, _) = rig.client();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": file.display().to_string()}),
        "project",
    );
    let working = PathBuf::from(opened["dir"].as_str().unwrap());
    let lock = signal_project::transaction::ProjectLock::acquire(&working).unwrap();
    let refused = rig.host().save_document().unwrap_err();
    assert!(refused.contains("another writer holds"), "{refused}");
    assert_eq!(a_line_of(&file), original, "nothing saved");
    let (answer, answered) = std::sync::mpsc::channel();
    rig.host().save_document_then(Box::new(move |result| {
        let _ = answer.send(result);
    }));
    no_reply(&mut rig, &mut ws, 200, &[]);
    assert!(answered.try_recv().is_err(), "waits for the lock");
    drop(lock);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let result = loop {
        rig.pump();
        if let Ok(result) = answered.try_recv() {
            break result;
        }
        assert!(std::time::Instant::now() < until, "no answer");
    };
    result.unwrap();
    assert!(
        a_line_of(&file).contains("freq = 100000"),
        "{}",
        a_line_of(&file)
    );
    rig.finish();
}

crate::both!(
    a_request_waiting_for_the_lock_is_not_run_on_another_project,
    a_save_waits_for_the_writes_queued_before_it,
    a_waiting_save_as_is_refused_while_writes_wait,
    a_save_whose_corrections_meet_a_held_lock_waits_or_fails,
    a_delayed_commit_is_never_written_into_another_project,
    save_then_open_waits_for_the_queued_writes,
    a_stale_revert_or_open_is_refused,
    a_request_after_a_queued_open_means_the_project_then_open,
    a_queued_live_edit_is_no_edit_at_an_open,
    delayed_writes_of_another_opening_are_refused_with_identical_files,
    queued_writes_get_an_outcome_at_exit,
);
