//! M2.8-1 AC1: the protocol with a `tungstenite` client against the null
//! driver: describe; meters and a scope stream; set and ramp, then the
//! effective value; trigger; commit, then the file; a plan swap updates
//! describe; a bad token, a missing hello and another version are refused;
//! (M2.8-7) vector streams of the physical-av demo.

mod common;

use std::fs;

use common::{Got, Options, Rig, Transport, connect, receive, rig, send};
use serde_json::{Value, json};
use signal_ui::frames::PARAMETERS;
use tungstenite::Message;

#[path = "protocol/notes.rs"]
mod notes;
#[path = "protocol/streams.rs"]
mod streams;

fn find<'a>(list: &'a Value, address: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|v| v["address"] == address)
        .unwrap_or_else(|| panic!("{address} in {list}"))
}

fn describe_gives_the_plan_its_controls_sinks_and_meters(transport: Transport) {
    let mut rig = rig(
        "describe",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let d = rig.request(&mut ws, 1, json!({"type": "describe"}), "describe");
    assert_eq!(d["planVersion"], 0);
    assert_eq!(d["sampleRate"], 48000);
    let osc = find(&d["instances"], "/a");
    assert_eq!(osc["module"], "std.sine_osc");
    let out = find(&osc["ports"], "/a.out");
    assert_eq!(
        (out["direction"].as_str(), out["shape"].as_str()),
        (Some("out"), Some("signal"))
    );
    assert!(out.get("kind").is_some() && out.get("unit").is_some() && out.get("range").is_some());
    let freq = find(&osc["parameters"], "/a.freq");
    assert_eq!(freq["base"], 440.0);
    for key in ["kind", "unit", "range", "default", "combine"] {
        assert!(freq.get(key).is_some(), "{key} in {freq}");
    }
    let gain = find(&d["controls"], "/out.gain");
    assert_eq!(gain["base"], 0.5);
    assert_eq!(gain["inFile"], true);
    assert_eq!(gain["ports"], json!(["/out.gain"]));
    assert!(gain["combine"].is_string());
    assert_eq!(
        d["sinks"],
        json!([{"index": 0, "address": "/out", "kind": "audio", "inputs": 2}])
    );
    assert_eq!(d["meters"]["output"].as_array().unwrap().len(), 2);
    assert_eq!(d["scopes"]["slots"], 8);
    rig.finish();
}

/// The `(base, effective)` of the first address of a parameter frame.
fn value(frame: &common::Frame) -> (f64, f64) {
    let values = frame.f64s();
    (values[0], values[1])
}

fn set_ramp_and_trigger_are_acknowledged_with_their_frame(transport: Transport) {
    let mut rig = rig(
        "edits",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let params = rig.request(
        &mut ws,
        1,
        json!({"type": "subscribe", "stream": "parameters", "addresses": ["/out.gain"], "rate": 60}),
        "subscribed",
    );
    let sub = params["sub"].as_u64().unwrap();
    let ack = rig.request(
        &mut ws,
        2,
        json!({"type": "set", "address": "/out.gain", "value": 0.25}),
        "ack",
    );
    assert_eq!(ack["outcome"], "scheduled");
    assert!(ack["frame"].as_u64().unwrap() >= ack["requested"].as_u64().unwrap());
    let set_at = ack["frame"].as_u64().unwrap();
    let frame = rig.wait(&mut ws, "gain 0.25", |got| {
        got.frame(PARAMETERS, sub)
            .filter(|f| f.first > set_at && value(f) == (0.25, 0.25))
    });
    assert_eq!(frame.count, 1);

    let ack = rig.request(
        &mut ws,
        3,
        json!({"type": "ramp", "address": "/out.gain", "to": 0.75, "frames": 4800}),
        "ack",
    );
    assert_eq!(ack["outcome"], "scheduled");
    let ramp_at = ack["frame"].as_u64().unwrap();
    rig.wait(&mut ws, "the ramp's end", |got| {
        got.frame(PARAMETERS, sub)
            .filter(|f| f.first > ramp_at + 4800 && value(f).1 == 0.75)
    });

    // Out of range: clamped, as the panel does.
    rig.request(
        &mut ws,
        4,
        json!({"type": "set", "address": "/out.gain", "value": 1e9}),
        "ack",
    );

    let ack = rig.request(
        &mut ws,
        5,
        json!({"type": "trigger", "address": "/env.trigger"}),
        "ack",
    );
    assert_eq!(ack["outcome"], "scheduled");
    let refused = rig.request(
        &mut ws,
        6,
        json!({"type": "trigger", "address": "/out.gain"}),
        "error",
    );
    assert_eq!(refused["code"], "unknown-address");
    let refused = rig.request(
        &mut ws,
        7,
        json!({"type": "set", "address": "/nowhere.x", "value": 1}),
        "error",
    );
    assert_eq!(refused["code"], "unknown-address");
    rig.finish();
}

fn commit_writes_the_file_once_and_the_watch_does_not_reload_it(transport: Transport) {
    let mut rig = rig(
        "commit",
        Options {
            transport,
            ..Options::default()
        },
    );
    let path = rig.dir.join("project.toml");
    let before = fs::read_to_string(&path).unwrap();
    let (mut ws, _) = rig.client();
    rig.request(
        &mut ws,
        1,
        json!({"type": "set", "address": "/out.gain", "value": 0.4}),
        "ack",
    );
    let committed = rig.request(
        &mut ws,
        2,
        json!({"type": "commit", "address": "/out.gain", "value": 0.4}),
        "committed",
    );
    assert_eq!(committed["sent"], true);
    assert_eq!(committed["writes"], 1);
    let expected =
        signal_project::write_parameter(&before, "out", "gain", Some(0.4), &["gain"]).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        expected,
        "only the value changed"
    );
    // The running project already holds the written file: the watch does
    // not reload it (several watch intervals pass).
    rig.no_reload(&mut ws, 500);
    // Another writer's identical edit is still seen, and applies nothing.
    fs::write(&path, format!("{expected}\n")).unwrap();
    let reload = rig.wait(&mut ws, "the reload of another write", |got| {
        got.of("reload").cloned()
    });
    assert_eq!(reload["sets"], 0, "{reload}");
    assert_eq!(reload["swap"], Value::Null);
    assert_eq!(reload["message"], "no change to apply");
    let d = rig.request(&mut ws, 3, json!({"type": "describe"}), "describe");
    assert_eq!(find(&d["controls"], "/out.gain")["base"], 0.4);
    // A control inside a composite is not editable; neither is a plan port
    // that is no top-level parameter.
    let refused = rig.request(
        &mut ws,
        4,
        json!({"type": "commit", "address": "/out.l", "value": 1}),
        "error",
    );
    assert_eq!(refused["code"], "not-editable");
    rig.finish();
}

/// Another writer's edit to `project.toml` that the watch cannot see (same
/// length, its modification time put back), followed by a commit: the
/// commit's write keeps it, and since the file it read is not what the
/// running project came from, the watch reloads the written file and applies
/// the edit (audit 2026-10-16, P2: content, not metadata, decides).
fn an_edit_the_watch_cannot_see_is_applied_by_the_next_commit(transport: Transport) {
    let mut rig = rig(
        "unseen",
        Options {
            transport,
            ..Options::default()
        },
    );
    let path = rig.dir.join("project.toml");
    let before = fs::read_to_string(&path).unwrap();
    let (mut ws, _) = rig.client();
    rig.request(&mut ws, 1, json!({"type": "describe"}), "describe");
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let edited = before.replace("freq = 440", "freq = 330");
    assert_eq!(edited.len(), before.len());
    fs::write(&path, &edited).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    rig.no_reload(&mut ws, 300);
    let committed = rig.request(
        &mut ws,
        2,
        json!({"type": "commit", "address": "/out.gain", "value": 0.4}),
        "committed",
    );
    assert_eq!(committed["sent"], true);
    let reload = rig.wait(&mut ws, "the reload of the written file", |got| {
        got.of("reload").cloned()
    });
    assert_eq!(reload["sets"], 1, "{reload}");
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("freq = 330"), "{text}");
    let d = rig.request(&mut ws, 3, json!({"type": "describe"}), "describe");
    let osc = find(&d["instances"], "/a");
    assert_eq!(find(&osc["parameters"], "/a.freq")["base"], 330.0);
    assert_eq!(find(&d["controls"], "/out.gain")["base"], 0.4);
    // The running project holds the file again: the next commit is quiet.
    rig.request(
        &mut ws,
        4,
        json!({"type": "commit", "address": "/out.gain", "value": 0.3}),
        "committed",
    );
    rig.no_reload(&mut ws, 300);
    rig.finish();
}

fn a_plan_swap_updates_describe(transport: Transport) {
    let mut rig = rig(
        "swap",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let d = rig.request(&mut ws, 1, json!({"type": "describe"}), "describe");
    assert_eq!(d["planVersion"], 0);
    let path = rig.dir.join("project.toml");
    let text = fs::read_to_string(&path)
        .unwrap()
        .replace(
            "out = { module",
            "c = { module = \"std.sine_osc\", freq = 330 }\nout = { module",
        )
        // `out.r` takes `c` instead of `a` (ADR 0054: one connection per input).
        .replace(
            "  { from = \"a.out\", to = \"out.r\" },",
            "  { from = \"c.out\", to = \"out.r\" },",
        );
    fs::write(&path, text).unwrap();
    let swapped = rig.wait(&mut ws, "describe after the swap", |got| {
        got.of("describe")
            .filter(|d| d["planVersion"].as_u64() > Some(0))
            .cloned()
    });
    find(&swapped["instances"], "/c");
    rig.finish();
}

fn a_bad_token_a_missing_hello_and_another_version_are_refused(transport: Transport) {
    let mut rig = rig(
        "refused",
        Options {
            transport,
            ..Options::default()
        },
    );
    let token = rig.host().token().to_owned();
    for (hello, code) in [
        (
            json!({"type": "hello", "protocol": 1, "token": "0".repeat(64)}),
            "unauthorized",
        ),
        (json!({"type": "hello", "protocol": 1}), "unauthorized"),
        (json!({"type": "describe"}), "unauthorized"),
        (
            json!({"type": "hello", "protocol": 2, "token": token}),
            "protocol",
        ),
    ] {
        let mut ws = connect(rig.host());
        send(&mut ws, hello.clone());
        let error = rig.wait(&mut ws, "the refusal", |got| got.of("error").cloned());
        assert_eq!(error["code"], code, "{hello}");
        // Then the connection is closed: nothing else is answered.
        let _ = ws.send(Message::text(
            json!({"type": "describe", "id": 1}).to_string(),
        ));
        let mut closed = false;
        for _ in 0..500 {
            rig.pump();
            match receive(&mut ws) {
                Some(Got::Closed) => {
                    closed = true;
                    break;
                }
                Some(got) => assert!(got.of("describe").is_none(), "answered after a refusal"),
                None => {}
            }
        }
        assert!(closed, "{hello}: the connection is closed");
    }
    // The stats count no client.
    let (mut ws, _) = rig.client();
    let stats = rig.request(&mut ws, 1, json!({"type": "stats"}), "stats");
    assert_eq!(stats["clients"].as_array().unwrap().len(), 1);
    rig.finish();
}

fn unknown_messages_are_answered_with_an_error(transport: Transport) {
    let mut rig: Rig = rig(
        "unknown",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let error = rig.request(&mut ws, 1, json!({"type": "dance"}), "error");
    assert_eq!(error["code"], "unknown-type");
    let pong = rig.request(&mut ws, 2, json!({"type": "ping"}), "pong");
    assert!(pong["frame"].is_u64());
    assert!(pong["latency"].is_u64(), "{pong}");
    rig.finish();
}

/// External review (Codex), item 3: a change to presentation files only
/// (`ui/…`: a style sheet, a panel) runs no reload (no load, plan or diff)
/// and is pushed as a `reload` that names the files and applies nothing;
/// an edit of `project.toml` is reloaded and applied; one that does not
/// load keeps the last good version, which a later presentation change
/// leaves as it is.
fn a_presentation_change_is_not_reloaded(transport: Transport) {
    let mut rig = rig(
        "presentation",
        Options {
            transport,
            ..Options::default()
        },
    );
    let path = rig.dir.join("project.toml");
    let before = fs::read_to_string(&path).unwrap();
    let (mut ws, _) = rig.client();
    rig.request(&mut ws, 1, json!({"type": "describe"}), "describe");
    let freq = |rig: &mut Rig, ws: &mut common::Ws, id: u64| {
        let d = rig.request(ws, id, json!({"type": "describe"}), "describe");
        let osc = find(&d["instances"], "/a");
        find(&osc["parameters"], "/a.freq")["base"].clone()
    };
    let reload = |rig: &mut Rig, ws: &mut common::Ws, what: &str| {
        rig.wait(ws, what, |got| {
            got.of("reload").or_else(|| got.of("reload.error")).cloned()
        })
    };
    fs::create_dir_all(rig.dir.join("ui")).unwrap();
    fs::write(rig.dir.join("ui/app.css"), "body { color: red }\n").unwrap();
    let pushed = reload(&mut rig, &mut ws, "the style sheet's push");
    assert_eq!(pushed["type"], "reload", "{pushed}");
    assert_eq!(pushed["presentation"], true, "{pushed}");
    assert_eq!(pushed["files"], json!(["ui/app.css"]));
    assert_eq!(pushed["sets"], 0);
    assert_eq!(pushed["swap"], Value::Null);
    assert_eq!(rig.host().reloads(), 0, "no reload for a style sheet");
    // The project's file: reloaded and applied.
    fs::write(&path, before.replace("freq = 440", "freq = 330")).unwrap();
    let pushed = reload(&mut rig, &mut ws, "the project file's reload");
    assert_eq!(pushed["type"], "reload", "{pushed}");
    assert_eq!(pushed["presentation"], false, "{pushed}");
    assert_eq!(pushed["files"], json!(["project.toml"]));
    assert_eq!(pushed["sets"], 1, "{pushed}");
    assert_eq!(rig.host().reloads(), 1);
    assert_eq!(freq(&mut rig, &mut ws, 2), 330.0);
    // A file that does not load: the last good version plays on.
    fs::write(&path, "schema_version = 1\n[project\n").unwrap();
    let pushed = reload(&mut rig, &mut ws, "the reload error");
    assert_eq!(pushed["type"], "reload.error", "{pushed}");
    assert_eq!(rig.host().reloads(), 2);
    assert_eq!(freq(&mut rig, &mut ws, 3), 330.0);
    // A panel changed meanwhile: told, not reloaded; still the last good one.
    fs::write(
        rig.dir.join("ui/main.html"),
        "<signal-panel></signal-panel>\n",
    )
    .unwrap();
    let pushed = reload(&mut rig, &mut ws, "the panel's push");
    assert_eq!(pushed["presentation"], true, "{pushed}");
    assert_eq!(pushed["files"], json!(["ui/main.html"]));
    assert_eq!(rig.host().reloads(), 2);
    assert_eq!(freq(&mut rig, &mut ws, 4), 330.0);
    rig.finish();
}

/// Review 2026-11-01 (host-queue-and-restart-edges): after a failed
/// restart (`transport.play` on a folder that no longer loads) `describe`
/// says the folder does not load and why; once it loads again and plays,
/// it says so.
fn describe_says_when_the_folder_does_not_load(transport: Transport) {
    let mut rig = rig(
        "unloaded",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let described = rig.request(&mut ws, 1, json!({"type": "describe"}), "describe");
    assert_eq!(described["loads"], true, "{described}");
    assert_eq!(described["diagnostics"], json!([]));
    let path = rig.dir.join("project.toml");
    let good = fs::read_to_string(&path).unwrap();
    fs::write(&path, "schema_version = 1\n[instances\n").unwrap();
    let refused = rig.request(&mut ws, 2, json!({"type": "transport.play"}), "error");
    assert_eq!(refused["code"], "does-not-load", "{refused}");
    let described = rig.request(&mut ws, 3, json!({"type": "describe"}), "describe");
    assert_eq!(described["playing"], false, "{described}");
    assert_eq!(described["loads"], false, "{described}");
    assert!(
        !described["diagnostics"].as_array().unwrap().is_empty(),
        "{described}"
    );
    fs::write(&path, good).unwrap();
    rig.request(&mut ws, 4, json!({"type": "transport.play"}), "transport");
    let described = rig.request(&mut ws, 5, json!({"type": "describe"}), "describe");
    assert_eq!(described["playing"], true, "{described}");
    assert_eq!(described["loads"], true, "{described}");
    rig.finish();
}

fn with_id(message: &Value, id: u64) -> Value {
    let mut message = message.clone();
    message["id"] = json!(id);
    message
}

both!(
    describe_gives_the_plan_its_controls_sinks_and_meters,
    set_ramp_and_trigger_are_acknowledged_with_their_frame,
    describe_says_when_the_folder_does_not_load,
    commit_writes_the_file_once_and_the_watch_does_not_reload_it,
    an_edit_the_watch_cannot_see_is_applied_by_the_next_commit,
    a_presentation_change_is_not_reloaded,
    a_plan_swap_updates_describe,
    a_bad_token_a_missing_hello_and_another_version_are_refused,
    unknown_messages_are_answered_with_an_error,
);
