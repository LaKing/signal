//! The power switch, the output's rate, and a device lost and found.

use std::fs;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use signal_audio::DeviceInfo;

use super::common::{Rig, Transport, devices};
use super::transport::rig_recording;
use super::{app_rig_listing, app_rig_with, common};

/// ADR 0033: Signal.app (`plays`) has no Play or Stop. Switched on, the
/// open project plays: at start, after `project.open`, and when switched on
/// again even if a `transport.stop` stopped it before; `transport.play`
/// (Project ▸ Restart from Files) plays it again from frame 0 while it
/// plays; switched off, nothing runs and a project opened then plays when
/// switched on.
fn it_plays_while_switched_on(transport: Transport) {
    let mut rig = app_rig_with("plays", transport, None, true);
    let (mut ws, _) = rig.client();
    let app = rig.request(&mut ws, 1, json!({"type": "app.get"}), "app");
    assert_eq!(
        (app["power"].clone(), app["playing"].clone()),
        (json!("on"), json!(true)),
        "plays at start"
    );
    // Restart from Files: the run starts again from frame 0.
    let before = rig.wait(&mut ws, "status", |got| {
        got.of("status")
            .filter(|s| s["playing"] == true && s["status"]["frame"].as_u64().unwrap_or(0) >= 4_800)
            .cloned()
    });
    let reached = before["status"]["frame"].as_u64().unwrap();
    let restarted = rig.request(&mut ws, 2, json!({"type": "transport.play"}), "transport");
    assert_eq!(restarted["playing"], true);
    let after = rig.wait(&mut ws, "status", |got| {
        got.of("status").filter(|s| s["playing"] == true).cloned()
    });
    assert!(
        after["status"]["frame"].as_u64().unwrap() < reached,
        "from frame 0 again: {after} after {reached}"
    );
    // A protocol stop still stops (`signal ui`, `signal mcp`, a script) and
    // holds through Setup ▸ Apply; the switch plays it again.
    rig.request(&mut ws, 3, json!({"type": "transport.stop"}), "transport");
    let applied = rig.request(
        &mut ws,
        30,
        json!({"type": "setup.apply", "buffer": 256}),
        "applied",
    );
    assert_eq!(applied["restarted"], false, "a deliberate stop holds");
    assert!(rig.host().controller().is_none());
    rig.request(
        &mut ws,
        4,
        json!({"type": "app.power", "on": false}),
        "power",
    );
    let on = rig.request(
        &mut ws,
        5,
        json!({"type": "app.power", "on": true}),
        "power",
    );
    assert_eq!(on["playing"], true, "on plays");
    // Opened while off: it plays once switched on.
    rig.request(
        &mut ws,
        6,
        json!({"type": "app.power", "on": false}),
        "power",
    );
    let path = rig.dir.display().to_string();
    let opened = rig.request(
        &mut ws,
        7,
        json!({"type": "project.open", "path": path}),
        "project",
    );
    assert_eq!(opened["loads"], true);
    assert!(rig.host().controller().is_none(), "nothing runs while off");
    let on = rig.request(
        &mut ws,
        8,
        json!({"type": "app.power", "on": true}),
        "power",
    );
    assert_eq!(on["playing"], true);
    // Opened while on: it plays.
    let opened = rig.request(
        &mut ws,
        9,
        json!({"type": "project.open", "path": path}),
        "project",
    );
    assert_eq!(opened["loads"], true);
    let app = rig.request(&mut ws, 10, json!({"type": "app.get"}), "app");
    assert_eq!(app["playing"], true);
    rig.finish();
}

/// The default output ("Null Out") running at `rate`, as listed.
fn listing_at(rate: u32) -> Vec<DeviceInfo> {
    let mut listed = devices();
    listed[0].rate = Some(rate);
    listed
}

/// Steps for `ms`: nothing is asked meanwhile.
fn idle(rig: &mut Rig, ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < until {
        rig.pump();
    }
}

/// The `app` push whose `playing` is `playing`.
fn app_playing(rig: &mut Rig, ws: &mut common::Ws, playing: bool) -> Value {
    // `app` is pushed on a change only, so a run that started before this
    // client said hello is not pushed to it (in a release build the start
    // can win that race over TCP): ask for the state too, as Signal.app's
    // window does when it connects, and take the reply or a push.
    common::send(ws, json!({"type": "app.get"}));
    rig.wait(ws, "app", |got| {
        got.of("app").filter(|a| a["playing"] == playing).cloned()
    })
}

/// The owner's decision of 2026-10-23 (ADR 0036): the device's clock is the
/// run's. The default output runs at 44.1 kHz and the project is written
/// for 48 kHz: it plays at 44.1 kHz, never switching the device, with a
/// notice (the incident of 2026-10-22 refused it). A stream the audio
/// system stops while playing (its rate changed) plays again at the
/// output's new rate; a deliberate stop holds.
fn a_project_plays_at_the_rate_of_the_output(transport: Transport) {
    let mut rig = app_rig_listing("device-wait", transport, None, true, listing_at(44_100));
    let (mut ws, _) = rig.client();
    let app = app_playing(&mut rig, &mut ws, true);
    assert_eq!(rig.host().sample_rate(), 44_100);
    let notes = app["notes"].as_array().unwrap();
    assert!(
        notes.iter().any(|n| n
            .as_str()
            .is_some_and(|n| n.starts_with("'Null Out' runs at 44100 Hz; ")
                && n.ends_with(" is written for 48000 Hz and plays at 44100 Hz"))),
        "{notes:?}"
    );
    // The audio system stops the stream (the rate changed while playing):
    // it plays again, at the new rate.
    rig.host().set_null_devices(listing_at(48_000));
    rig.host().fail_output(
        "the device 'Null Out' changed its sample rate to 48000 Hz while playing at 44100 Hz",
    );
    let app = app_playing(&mut rig, &mut ws, false);
    assert_eq!(
        app["message"],
        "the device 'Null Out' changed its sample rate to 48000 Hz while playing at 44100 Hz; stopped, Signal tries the output again in a moment"
    );
    let app = app_playing(&mut rig, &mut ws, true);
    assert_eq!(
        app["message"],
        "the output runs at 48000 Hz: playing again from frame 0"
    );
    assert_eq!(rig.host().sample_rate(), 48_000);
    // Stopped on purpose: the device coming back does not play it.
    rig.host()
        .fail_output("the device 'Null Out' went away while playing");
    app_playing(&mut rig, &mut ws, false);
    rig.request(&mut ws, 2, json!({"type": "transport.stop"}), "transport");
    rig.host().set_null_devices(listing_at(44_100));
    idle(&mut rig, 1_300);
    assert!(rig.host().controller().is_none(), "a deliberate stop holds");
    rig.finish();
}

/// Review of 2026-10-23: an output that is there when the run stopped (a
/// rate switched away and back, a device busy for a moment) is tried once
/// at the next look, at the rate it runs at then (ADR 0036).
fn a_device_back_is_tried_once(transport: Transport) {
    let mut rig = app_rig_listing("device-once", transport, None, true, listing_at(48_000));
    let (mut ws, _) = rig.client();
    app_playing(&mut rig, &mut ws, true);
    rig.host()
        .fail_output("the device 'Null Out' changed its sample rate while playing at 48000 Hz");
    let app = app_playing(&mut rig, &mut ws, false);
    assert_eq!(
        app["message"],
        "the device 'Null Out' changed its sample rate while playing at 48000 Hz; stopped, Signal tries the output again in a moment"
    );
    let app = app_playing(&mut rig, &mut ws, true);
    assert_eq!(
        app["message"],
        "the output runs at 48000 Hz: playing again from frame 0"
    );
    // Stopped while the device runs at 44.1 kHz: it plays at 44.1 kHz,
    // the project's sample_rate unchanged.
    rig.host().set_null_devices(listing_at(44_100));
    rig.host().fail_output(
        "the device 'Null Out' changed its sample rate to 44100 Hz while playing at 48000 Hz",
    );
    app_playing(&mut rig, &mut ws, false);
    let app = app_playing(&mut rig, &mut ws, true);
    assert_eq!(
        app["message"],
        "the output runs at 44100 Hz: playing again from frame 0"
    );
    let text = fs::read_to_string(rig.dir.join("project.toml")).unwrap();
    assert!(
        text.contains("sample_rate = 48000"),
        "the file is not changed"
    );
    rig.finish();
}

/// `signal ui` and `signal mcp` (not app mode): a stream the audio system
/// stops keeps the run, so what it recorded is written when it finishes,
/// and the fault is reported once for the command to end with.
fn signal_ui_keeps_a_run_whose_output_stopped(transport: Transport) {
    let mut rig = rig_recording("output-fault", transport);
    let (_ws, _) = rig.client();
    assert_eq!(rig.host().output_fault(), None);
    rig.host()
        .fail_output("the device 'X' went away while playing");
    let told = rig.host().step();
    assert_eq!(told, ["the device 'X' went away while playing"]);
    let told = rig.host().step();
    assert!(
        !told.iter().any(|m| m.contains("went away")),
        "once: {told:?}"
    );
    assert!(rig.host().controller().is_some(), "the run is kept");
    assert_eq!(
        rig.host().output_fault(),
        Some("the device 'X' went away while playing")
    );
    let host = rig.host.take().unwrap();
    assert!(
        host.finish().is_some(),
        "what it recorded is there to write"
    );
    rig.finish();
}

crate::both!(
    a_device_back_is_tried_once,
    signal_ui_keeps_a_run_whose_output_stopped,
    a_project_plays_at_the_rate_of_the_output,
    it_plays_while_switched_on,
);
