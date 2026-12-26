//! Stopped and playing, muted instances, corrected values and clients that
//! connect while the power is off.

use std::fs;

use serde_json::{Value, json};
use signal_engine::RtPolicy;
use signal_ui::setup::Setup;

use super::common::{Options, Rig, Transport, copy_dir, rig, root};
use super::{app_rig, common, status};

fn it_starts_stopped_plays_and_stops(transport: Transport) {
    let mut rig = app_rig("transport", transport, None);
    let (mut ws, _) = rig.client();
    let app = rig.request(&mut ws, 1, json!({"type": "app.get"}), "app");
    assert_eq!(app["playing"], false);
    assert_eq!(app["project"]["dir"], rig.dir.display().to_string());
    assert_eq!(app["project"]["sampleRate"], 48_000);
    assert_eq!(app["project"]["diagnostics"], json!([]));
    let described = rig.request(&mut ws, 2, json!({"type": "describe"}), "describe");
    assert_eq!(described["playing"], false);
    assert!(
        described["controls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["address"] == "/out.gain"),
        "the parameter list is there while stopped: {described}"
    );

    let played = rig.request(&mut ws, 3, json!({"type": "transport.play"}), "transport");
    assert_eq!(played["playing"], true);
    // Every client is told what plays now, then the status line follows.
    let described = rig.wait(&mut ws, "describe", |got| {
        got.of("describe").filter(|d| d["playing"] == true).cloned()
    });
    assert_eq!(described["meters"]["output"][0]["label"], "out 1 → 1");
    let line = status(&mut rig, &mut ws, true);
    assert_eq!(line["status"]["xruns"], 0);
    assert_eq!(line["status"]["buffer"], 128, "the Setup's buffer");
    assert!(line["line"].as_str().unwrap().starts_with("frame "));

    let stopped = rig.request(&mut ws, 4, json!({"type": "transport.stop"}), "transport");
    assert_eq!(stopped["playing"], false);
    let line = status(&mut rig, &mut ws, false);
    assert!(line["status"]["frame"].as_u64().unwrap() > 0, "{line}");
    rig.finish();
}

fn a_project_that_does_not_load_shows_its_diagnostics(transport: Transport) {
    let mut rig = app_rig("broken", transport, None);
    fs::write(
        rig.dir.join("project.toml"),
        "schema_version = 1\n[instances\n",
    )
    .unwrap();
    let (mut ws, _) = rig.client();
    let dir = rig.dir.display().to_string();
    let opened = rig.request(
        &mut ws,
        1,
        json!({"type": "project.open", "path": dir}),
        "project",
    );
    assert_eq!(opened["loads"], false);
    let app = rig.request(&mut ws, 2, json!({"type": "app.get"}), "app");
    assert!(!app["project"]["diagnostics"].as_array().unwrap().is_empty());
    assert_eq!(app["project"]["sampleRate"], Value::Null);
    let refused = rig.request(&mut ws, 3, json!({"type": "transport.play"}), "error");
    assert_eq!(refused["code"], "does-not-load");
    let app = rig.request(&mut ws, 4, json!({"type": "app.get"}), "app");
    assert_eq!(app["message"], "the project does not load");
    rig.finish();
}

fn opening_a_project_stops_records_it_and_serves_its_panels(transport: Transport) {
    let mut rig = app_rig("open", transport, None);
    let kick = rig.dir.parent().unwrap().join("kick");
    copy_dir(&root().join("projects/kick"), &kick);
    let (mut ws, _) = rig.client();
    // The tone project has no ui/ folder.
    let none = rig.request(
        &mut ws,
        1,
        json!({"type": "panel.check", "file": "main.html"}),
        "error",
    );
    assert_eq!(none["code"], "unknown-panel");
    rig.request(&mut ws, 2, json!({"type": "transport.play"}), "transport");
    let opened = rig.request(
        &mut ws,
        3,
        json!({"type": "project.open", "path": kick.display().to_string()}),
        "project",
    );
    assert_eq!(opened["loads"], true);
    let app = rig.request(&mut ws, 4, json!({"type": "app.get"}), "app");
    assert_eq!(app["playing"], false, "opening stops");
    assert_eq!(app["project"]["sampleRate"], 96_000);
    assert_eq!(Setup::load(&rig.setup).0.last_project, Some(kick.clone()));
    let checked = rig.request(
        &mut ws,
        5,
        json!({"type": "panel.check", "file": "main.html"}),
        "panel.check",
    );
    assert_eq!(checked["file"], "ui/main.html");
    assert_eq!(checked["ok"], true, "{checked}");
    rig.finish();
    let _ = fs::remove_dir_all(&kick);
}

fn apply_takes_the_wake_policy_and_plays_again(transport: Transport) {
    let mut rig = app_rig("apply", transport, None);
    let (mut ws, _) = rig.client();
    let setup = rig.request(&mut ws, 1, json!({"type": "setup.get"}), "setup");
    assert_eq!(setup["setup"]["rtPolicy"], "park50");
    assert!(
        setup["rtPolicies"]
            .as_array()
            .unwrap()
            .contains(&json!("semaphore"))
    );
    let stopped = rig.request(
        &mut ws,
        2,
        json!({"type": "setup.apply", "rtPolicy": "budget-spin"}),
        "applied",
    );
    assert_eq!(stopped["restarted"], false, "stopped: saved only");
    assert_eq!(Setup::load(&rig.setup).0.rt_policy, RtPolicy::BudgetSpin);
    rig.request(&mut ws, 3, json!({"type": "transport.play"}), "transport");
    let applied = rig.request(
        &mut ws,
        4,
        json!({"type": "setup.apply", "rtPolicy": "semaphore", "buffer": 256}),
        "applied",
    );
    assert_eq!(applied["restarted"], true, "{applied}");
    assert_eq!(applied["frame"], 0);
    assert_eq!(applied["run"]["buffer"], 256);
    let saved = Setup::load(&rig.setup).0;
    assert_eq!((saved.rt_policy, saved.buffer), (RtPolicy::Semaphore, 256));
    let app = rig.request(&mut ws, 5, json!({"type": "app.get"}), "app");
    assert_eq!(app["message"], "applied; playing again from frame 0");
    let refused = rig.request(
        &mut ws,
        6,
        json!({"type": "setup.apply", "rtPolicy": "spin-forever"}),
        "error",
    );
    assert_eq!(refused["code"], "bad-value");
    rig.finish();
}

fn a_chosen_device_is_found_again_by_identity(transport: Transport) {
    let mut rig = app_rig("choices", transport, None);
    let (mut ws, _) = rig.client();
    let listed = rig.request(
        &mut ws,
        1,
        json!({"type": "setup.devices", "choices": {
            "output": {"name": "Null Four", "id": "null:null-four"},
            "input": {"name": "Null In", "id": "null:gone"},
        }}),
        "setup.devices",
    );
    let four = listed["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["name"] == "Null Four")
        .unwrap()["index"]
        .clone();
    assert_eq!(listed["choices"]["output"], json!({"found": four}));
    assert_eq!(
        listed["choices"]["input"]["unresolved"],
        "the saved input 'Null In' (id null:gone) is not present; choose a device"
    );
    rig.request(&mut ws, 2, json!({"type": "transport.play"}), "transport");
    let refused = rig.request(
        &mut ws,
        3,
        json!({"type": "setup.devices", "refresh": true}),
        "error",
    );
    assert_eq!(
        refused["message"],
        "switch the power off to refresh: listing devices pauses metering and status"
    );
    rig.finish();
}

fn signal_ui_refuses_the_app_s_messages(transport: Transport) {
    let mut rig = rig(
        "not-app",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    for (id, kind) in [(1, "project.open"), (2, "project.revert"), (3, "app.get")] {
        let refused = rig.request(&mut ws, id, json!({"type": kind, "path": "/tmp"}), "error");
        assert_eq!(refused["code"], "not-allowed", "{kind}");
    }
    let described = rig.request(&mut ws, 4, json!({"type": "describe"}), "describe");
    assert_eq!(described["playing"], true, "signal ui still plays");
    rig.finish();
}

/// M2.12-1 (ADR 0029 §2): `signal ui` stops on `transport.stop` and plays
/// the project it serves again from frame 0 on `transport.play`, `describe`
/// pushed after each; a run that records refuses both.
fn signal_ui_stops_and_plays(transport: Transport) {
    let mut rig = rig(
        "ui-transport",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    for _ in 0..8 {
        rig.pump();
    }
    let stopped = rig.request(&mut ws, 1, json!({"type": "transport.stop"}), "transport");
    assert_eq!(stopped["playing"], false);
    let described = rig.request(&mut ws, 2, json!({"type": "describe"}), "describe");
    assert_eq!(described["playing"], false, "{described}");
    let pong = rig.request(&mut ws, 3, json!({"type": "ping"}), "pong");
    assert_eq!(pong["frame"], Value::Null, "nothing runs");
    let played = rig.request(&mut ws, 4, json!({"type": "transport.play"}), "transport");
    assert_eq!(played["playing"], true);
    let pong = rig.request(&mut ws, 5, json!({"type": "ping"}), "pong");
    assert!(
        pong["frame"].as_u64().is_some_and(|f| f < 48_000),
        "played again from frame 0: {pong}"
    );
    rig.finish();

    let mut rig = rig_recording("ui-transport-recording", transport);
    let (mut ws, _) = rig.client();
    for (id, kind) in [(1, "transport.stop"), (2, "transport.play")] {
        let refused = rig.request(&mut ws, id, json!({"type": kind}), "error");
        assert_eq!(refused["code"], "recording", "{kind}");
    }
    let described = rig.request(&mut ws, 3, json!({"type": "describe"}), "describe");
    assert_eq!(described["playing"], true, "a recording run plays on");
    rig.finish();
}

pub(super) fn rig_recording(name: &str, transport: Transport) -> Rig {
    rig(
        name,
        Options {
            transport,
            recording: true,
            ..Options::default()
        },
    )
}

/// The prompt's Save of the unsaved controls, answered at once (no other
/// writer holds the lock).
fn write_unsaved(rig: &mut Rig) -> Result<(), String> {
    let (answer, answered) = std::sync::mpsc::channel();
    rig.host().write_unsaved_then(Box::new(move |result| {
        let _ = answer.send(result);
    }));
    answered.try_recv().expect("answered at once")
}

/// M2.8-8: a commit that fails while stopped is unsaved, and stays so (its
/// value live) once the project plays: a new run plays the file, and the
/// host plays the unsaved value again in it.
fn a_failed_stopped_commit_is_still_unsaved_when_playing(transport: Transport) {
    let mut rig = app_rig("unsaved", transport, None);
    let (mut ws, _) = rig.client();
    let Some(read_only) = common::ReadOnly::new(&rig.dir) else {
        return rig.finish();
    };
    let refused = rig.request(
        &mut ws,
        1,
        json!({"type": "commit", "address": "/out.gain", "value": 0.125}),
        "error",
    );
    assert_eq!(refused["code"], "write-failed");
    let unsaved = rig.unsaved(&mut ws, "listed while stopped", |u| u["count"] == 1);
    assert_eq!(unsaved["parameters"][0]["address"], "/out.gain");
    rig.request(&mut ws, 2, json!({"type": "transport.play"}), "transport");
    let described = rig.request(&mut ws, 3, json!({"type": "describe"}), "describe");
    assert_eq!(described["playing"], true);
    assert_eq!(described["unsaved"]["count"], 1, "still unsaved");
    assert_eq!(
        described["unsaved"]["parameters"][0]["error"],
        refused["message"]
    );
    let sub = rig.watch_parameter(&mut ws, 4, "/out.gain");
    rig.wait_base(&mut ws, sub, 0.125);
    // The window's "Save changes?": asked about, and written by its Save.
    assert_eq!(rig.host().unwritten(), 1);
    assert!(write_unsaved(&mut rig).is_err());
    drop(read_only);
    if transport == Transport::Local {
        write_unsaved(&mut rig).unwrap();
        assert_eq!(rig.host().unwritten(), 0);
    } else {
        rig.request(
            &mut ws,
            5,
            json!({"type": "retry", "address": "/out.gain"}),
            "committed",
        );
    }
    rig.unsaved(&mut ws, "saved", |u| u["count"] == 0);
    rig.finish();
}

/// M2.8-11: the power switch. Off stops the run (the project stays open),
/// refuses Play and is never written to the Setup; on plays again if it
/// played, and stays stopped if it did not.
fn power_off_stops_and_on_restores(transport: Transport) {
    let mut rig = app_rig("power", transport, None);
    let (mut ws, _) = rig.client();
    let setup_before = fs::read(&rig.setup).ok();
    let app = rig.request(&mut ws, 1, json!({"type": "app.get"}), "app");
    assert_eq!(app["power"], "on", "Signal.app starts switched on");
    rig.request(&mut ws, 2, json!({"type": "transport.play"}), "transport");

    let off = rig.request(
        &mut ws,
        3,
        json!({"type": "app.power", "on": false}),
        "power",
    );
    assert_eq!(
        (off["on"].clone(), off["playing"].clone()),
        (json!(false), json!(false))
    );
    assert!(rig.host().controller().is_none(), "no run while off");
    assert!(!rig.host().powered());
    let app = rig.request(&mut ws, 4, json!({"type": "app.get"}), "app");
    assert_eq!(app["power"], "off");
    assert_eq!(app["project"]["dir"], rig.dir.display().to_string());
    let refused = rig.request(&mut ws, 5, json!({"type": "transport.play"}), "error");
    assert_eq!(refused["code"], "powered-off");
    let described = rig.request(&mut ws, 6, json!({"type": "describe"}), "describe");
    assert!(
        !described["controls"].as_array().unwrap().is_empty(),
        "the project stays open"
    );

    let on = rig.request(
        &mut ws,
        7,
        json!({"type": "app.power", "on": true}),
        "power",
    );
    assert_eq!(
        (on["on"].clone(), on["playing"].clone()),
        (json!(true), json!(true)),
        "it played"
    );
    rig.request(&mut ws, 8, json!({"type": "transport.stop"}), "transport");
    rig.request(
        &mut ws,
        9,
        json!({"type": "app.power", "on": false}),
        "power",
    );
    let on = rig.request(
        &mut ws,
        10,
        json!({"type": "app.power", "on": true}),
        "power",
    );
    assert_eq!(on["playing"], false, "stopped stays stopped");
    assert_eq!(
        fs::read(&rig.setup).ok(),
        setup_before,
        "the power is never written"
    );
    rig.finish();
}

/// A sine through a `std.scale` (as kick909's `attack` reaches its click):
/// a `mul` of −1e5 (the end of its range, ADR 0043) on a sine scaled by 20
/// takes the scale's output beyond ±10⁶.
const SCALED: &str = r#"schema_version = 1

[project]
name = "scaled"
sample_rate = 48000
seed = 1

[instances]
osc = { module = "std.sine_osc", freq = 440 }
click = { module = "std.scale", mul = 0.5 }
out = { module = "std.audio_out", gain = 0.25 }

[wiring]
connections = [
  { from = "osc.out", to = "click.in", scale = 20 },
  { from = "click.out", to = "out.l" },
  { from = "click.out", to = "out.r" },
]
"#;

/// The owner's kick (2026-10-25): a control dragged to its range's end took
/// an instance's output beyond ±10⁶, the fault guard muted it for the run,
/// and setting the control back (a snapshot's restore) showed the value but
/// brought no sound, with nothing saying why. The window now says which
/// instance is muted, why and how it comes back, for as long as the run
/// lasts; playing again clears it.
fn a_muted_instance_is_shown_until_the_project_plays_again(transport: Transport) {
    let source = std::env::temp_dir().join(format!(
        "signal-ui-app-muted-source-{transport:?}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&source);
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("project.toml"), SCALED).unwrap();
    let mut rig = app_rig("muted", transport, Some(&source));
    let (mut ws, _) = rig.client();
    rig.request(&mut ws, 1, json!({"type": "transport.play"}), "transport");
    let app = rig.request(&mut ws, 2, json!({"type": "app.get"}), "app");
    assert_eq!(app["muted"], Value::Null, "nothing muted yet: {app}");

    let set = |value: f64| json!({"type": "commit", "address": "/click.mul", "value": value});
    rig.request(&mut ws, 3, set(-1e5), "committed");
    let muted = rig.wait(&mut ws, "muted", |got| {
        got.of("app")
            .and_then(|a| a["muted"].as_str())
            .map(str::to_owned)
    });
    assert!(
        muted.starts_with("/click was muted at frame ") && muted.contains("beyond ±10⁶"),
        "{muted}"
    );
    // Back in range: the control takes the value, the instance stays muted,
    // and the window still says so.
    rig.request(&mut ws, 4, set(0.5), "committed");
    let app = rig.request(&mut ws, 5, json!({"type": "app.get"}), "app");
    assert_eq!(app["muted"], json!(muted), "still muted: {app}");
    assert_eq!(
        app["mutedInstances"],
        json!(["/click"]),
        "for the schematic: {app}"
    );

    rig.request(&mut ws, 6, json!({"type": "transport.stop"}), "transport");
    rig.request(&mut ws, 7, json!({"type": "transport.play"}), "transport");
    let app = rig.request(&mut ws, 8, json!({"type": "app.get"}), "app");
    assert_eq!(app["muted"], Value::Null, "a new run: {app}");
    assert_eq!(app["mutedInstances"], json!([]), "{app}");

    // Muted again (and the file set back), then the power off: no run, no
    // note; on, a new run from the file plays it.
    let mute = |rig: &mut Rig, ws: &mut common::Ws, id: u64| {
        rig.request(ws, id, set(-1e5), "committed");
        rig.wait(ws, "muted again", |got| {
            got.of("app").and_then(|a| a["muted"].as_str()).map(drop)
        });
        rig.request(ws, id + 1, set(0.5), "committed");
    };
    mute(&mut rig, &mut ws, 9);
    rig.request(
        &mut ws,
        11,
        json!({"type": "app.power", "on": false}),
        "power",
    );
    let app = rig.request(&mut ws, 12, json!({"type": "app.get"}), "app");
    assert_eq!(app["muted"], Value::Null, "switched off: {app}");
    let on = rig.request(
        &mut ws,
        13,
        json!({"type": "app.power", "on": true}),
        "power",
    );
    assert_eq!(on["playing"], true);
    let app = rig.request(&mut ws, 14, json!({"type": "app.get"}), "app");
    assert_eq!(app["muted"], Value::Null, "switched on again: {app}");

    // A swap that removes the muted instance (renamed by another writer)
    // brings a new, unfaulted one: the note goes.
    mute(&mut rig, &mut ws, 15);
    let renamed = fs::read_to_string(rig.dir.join("project.toml"))
        .unwrap()
        .replace("click", "clack");
    fs::write(rig.dir.join("project.toml"), renamed).unwrap();
    rig.wait(&mut ws, "the note gone after the swap", |got| {
        got.of("app").filter(|a| a["muted"].is_null()).map(drop)
    });

    // Opening a project (this one again) ends the run and the note.
    let clack = |value: f64| json!({"type": "commit", "address": "/clack.mul", "value": value});
    rig.request(&mut ws, 17, clack(-1e5), "committed");
    rig.wait(&mut ws, "muted once more", |got| {
        got.of("app").and_then(|a| a["muted"].as_str()).map(drop)
    });
    rig.request(&mut ws, 18, clack(0.5), "committed");
    let dir = rig.dir.display().to_string();
    rig.request(
        &mut ws,
        19,
        json!({"type": "project.open", "path": dir}),
        "project",
    );
    let app = rig.request(&mut ws, 20, json!({"type": "app.get"}), "app");
    assert_eq!(app["muted"], Value::Null, "opened: {app}");
    rig.finish();
    let _ = fs::remove_dir_all(&source);
}

/// The note names the first muted instance, then up to 8 others and how
/// many more; a fault's reason chooses how it says the instance comes back.
fn the_muted_note_lists_eight_then_counts(transport: Transport) {
    let source = std::env::temp_dir().join(format!(
        "signal-ui-app-muted-many-source-{transport:?}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&source);
    fs::create_dir_all(&source).unwrap();
    // Eleven scales of one sine, each muted by the same `mul`, summed by a
    // tree of `std.mix` (ADR 0054: one connection per input): `z0`..`z2`
    // take four each, scaled by 0.001 so that no mix reaches the bound
    // before its sources, and `z3` the three.
    let mut text = String::from(
        "schema_version = 1\n\n[project]\nname = \"many\"\nsample_rate = 48000\nseed = 1\n\n[instances]\nosc = { module = \"std.sine_osc\", freq = 440 }\nk = { module = \"std.const\", value = 1 }\nout = { module = \"std.audio_out\", gain = 0.25 }\n",
    );
    let mut wires = String::new();
    for z in 0..4 {
        text.push_str(&format!("z{z} = {{ module = \"std.mix\" }}\n"));
    }
    for n in 0..11 {
        text.push_str(&format!(
            "s{n:02} = {{ module = \"std.scale\", mul = 0.5 }}\n"
        ));
        let (mix, input) = (n / 4, ["a", "b", "c", "d"][n % 4]);
        wires.push_str(&format!(
            "  {{ from = \"osc.out\", to = \"s{n:02}.in\", scale = 20 }},\n  {{ from = \"k.out\", to = \"s{n:02}.mul\" }},\n  {{ from = \"s{n:02}.out\", to = \"z{mix}.{input}\", scale = 0.001 }},\n"
        ));
    }
    wires.push_str(
        "  { from = \"z0.out\", to = \"z3.a\" },\n  { from = \"z1.out\", to = \"z3.b\" },\n  { from = \"z2.out\", to = \"z3.c\" },\n  { from = \"z3.out\", to = \"out.l\" },\n",
    );
    text.push_str(&format!("\n[wiring]\nconnections = [\n{wires}]\n"));
    fs::write(source.join("project.toml"), text).unwrap();
    let mut rig = app_rig("muted-many", transport, Some(&source));
    let (mut ws, _) = rig.client();
    rig.request(&mut ws, 1, json!({"type": "transport.play"}), "transport");
    rig.request(
        &mut ws,
        2,
        json!({"type": "commit", "address": "/k.value", "value": 1e5}),
        "committed",
    );
    let muted = rig.wait(&mut ws, "eleven muted", |got| {
        got.of("app")
            .and_then(|a| a["muted"].as_str())
            .filter(|m| m.contains("and 2 more"))
            .map(str::to_owned)
    });
    assert!(muted.starts_with("/s00 was muted at frame "), "{muted}");
    assert!(muted.contains("with its values back in range"), "{muted}");
    assert!(
        muted.contains("(also muted: /s01, /s02, /s03, /s04, /s05, /s06, /s07, /s08 and 2 more)"),
        "{muted}"
    );
    rig.finish();
    let _ = fs::remove_dir_all(&source);
}

/// ADR 0042, 0043 (the operator's decision of 2026-10-25): a project whose
/// files hold a value outside its range or value set opens and plays, and
/// Signal.app lists the corrections as warnings beside its diagnostics.
fn corrected_values_are_listed_as_warnings(transport: Transport) {
    let source = std::env::temp_dir().join(format!(
        "signal-ui-app-corrected-source-{transport:?}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&source);
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("project.toml"),
        "schema_version = 1\n\n[project]\nname = \"corrected\"\nsample_rate = 48000\nseed = 1\n\n\
         [instances]\no = { module = \"std.osc\", freq = 250000, shape = 2.01 }\n\
         out = { module = \"std.audio_out\", gain = 0.25 }\n\n\
         [wiring]\nconnections = [{ from = \"o.out\", to = \"out.l\" }]\n",
    )
    .unwrap();
    let mut rig = app_rig("corrected", transport, Some(&source));
    let (mut ws, _) = rig.client();
    let played = rig.request(&mut ws, 1, json!({"type": "transport.play"}), "transport");
    assert_eq!(played["playing"], true, "it plays");
    let app = rig.request(&mut ws, 2, json!({"type": "app.get"}), "app");
    assert_eq!(app["project"]["diagnostics"], json!([]), "{app}");
    let warnings = app["project"]["warnings"].to_string();
    assert!(
        warnings.contains("warning: /o.freq: value 250000 is outside [0, 100000]: 100000 plays")
            && warnings.contains("warning: /o.shape: value 2.01 is not one of 0 sine, 1 saw, 2 square, 3 triangle: 2 plays"),
        "{warnings}"
    );
    rig.finish();
    let _ = fs::remove_dir_all(&source);
}

/// auditor-1-power-initial-state: a client that connects while the app is
/// off (the panel's frame, reloaded because another project was opened) is
/// told so in `welcome`; no subscription is taken while off and no stream
/// frame reaches any client.
fn a_client_connecting_while_off_is_told_and_gets_no_frames(transport: Transport) {
    let mut rig = app_rig("power-welcome", transport, None);
    let kick = rig.dir.parent().unwrap().join("kick");
    copy_dir(&root().join("projects/kick"), &kick);
    let (mut a, _) = rig.client();
    rig.request(&mut a, 1, json!({"type": "transport.play"}), "transport");
    let sub = rig.watch_parameter(&mut a, 2, "/out.gain");
    rig.wait(&mut a, "a parameters frame", |got| got.frame(3, sub));

    rig.request(
        &mut a,
        3,
        json!({"type": "app.power", "on": false}),
        "power",
    );
    let opened = rig.request(
        &mut a,
        4,
        json!({"type": "project.open", "path": kick.display().to_string()}),
        "project",
    );
    assert_eq!(opened["loads"], true);

    let token = rig.host().token().to_owned();
    let mut b = common::connect(rig.host());
    common::send(
        &mut b,
        json!({"type": "hello", "protocol": 1, "token": token}),
    );
    let welcome = rig.wait(&mut b, "welcome", |got| got.of("welcome").cloned());
    assert_eq!(welcome["power"], "off", "told before it can subscribe");
    let refused = rig.request(
        &mut b,
        1,
        json!({"type": "subscribe", "stream": "parameters", "addresses": ["/out.gain"]}),
        "error",
    );
    assert_eq!(refused["code"], "powered-off");

    let until = std::time::Instant::now() + std::time::Duration::from_millis(300);
    while std::time::Instant::now() < until {
        rig.pump();
        for ws in [&mut a, &mut b] {
            while let Some(got) = common::receive(ws) {
                assert!(
                    !matches!(got, common::Got::Frame(_)),
                    "a stream frame while off"
                );
            }
        }
    }
    let on = rig.request(&mut b, 2, json!({"type": "app.power", "on": true}), "power");
    assert_eq!(
        on["playing"], false,
        "the project opened while off is stopped"
    );
    rig.request(
        &mut b,
        3,
        json!({"type": "subscribe", "stream": "parameters", "addresses": ["/out.gain"]}),
        "subscribed",
    );
    rig.finish();
    let _ = fs::remove_dir_all(&kick);
}

crate::both!(
    power_off_stops_and_on_restores,
    a_muted_instance_is_shown_until_the_project_plays_again,
    the_muted_note_lists_eight_then_counts,
    corrected_values_are_listed_as_warnings,
    a_client_connecting_while_off_is_told_and_gets_no_frames,
    a_failed_stopped_commit_is_still_unsaved_when_playing,
    it_starts_stopped_plays_and_stops,
    a_project_that_does_not_load_shows_its_diagnostics,
    opening_a_project_stops_records_it_and_serves_its_panels,
    apply_takes_the_wake_policy_and_plays_again,
    a_chosen_device_is_found_again_by_identity,
    signal_ui_refuses_the_app_s_messages,
    signal_ui_stops_and_plays,
);
