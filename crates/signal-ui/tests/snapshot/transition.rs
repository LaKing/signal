//! The snapshots' order, and a restore's moves over its transition.

use std::fs;

use serde_json::{Value, json};
use signal_project::snapshot::SNAPSHOTS_FILE;

use super::common::{Options, Rig, Transport, Ws, rig};
use super::{common, drain, tone};

/// ADR 0041 §9 (the owner's request of 2026-10-25): `snapshot.move` puts a
/// snapshot at a place in the person's order, kept as text; lists come in
/// that order and every client is pushed the new one; a stale base is a
/// conflict; a place past the end is the last; a place that is no whole
/// number is refused.
fn snapshots_are_moved_into_the_order(transport: Transport) {
    let mut rig = tone("snapshot-move", transport);
    let (mut ws, _) = rig.client();
    let (mut other, _) = rig.client();
    for (id, name) in [(1, "Verse A"), (2, "chorus"), (3, "Bridge")] {
        rig.request(
            &mut ws,
            id,
            json!({"type": "snapshot.save", "name": name}),
            "snapshot.saved",
        );
    }
    let names = |list: &Value| -> Vec<String> {
        list["snapshots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let list = rig.request(&mut ws, 4, json!({"type": "snapshot.list"}), "snapshots");
    assert_eq!(names(&list), ["Verse A", "chorus", "Bridge"], "saved order");
    drain(&mut rig, &mut other, 200);
    let moved = rig.request(
        &mut ws,
        5,
        json!({"type": "snapshot.move", "name": "chorus", "to": 0, "base": list["base"]}),
        "snapshot.moved",
    );
    assert_eq!(moved["index"], 0);
    assert_eq!(names(&moved), ["chorus", "Verse A", "Bridge"]);
    let pushed = rig.wait(&mut other, "the pushed list", |got| {
        got.of("snapshots").cloned()
    });
    assert_eq!(names(&pushed), ["chorus", "Verse A", "Bridge"]);
    assert_eq!(pushed["base"], moved["base"]);
    let text = fs::read_to_string(rig.dir.join(SNAPSHOTS_FILE)).unwrap();
    assert!(
        text.contains("order = [\"chorus\", \"Verse A\", \"Bridge\"]"),
        "{text}"
    );
    let stale = rig.request(
        &mut ws,
        6,
        json!({"type": "snapshot.move", "name": "chorus", "to": 0, "base": list["base"]}),
        "error",
    );
    assert_eq!(stale["code"], "conflict");
    assert_eq!(stale["base"], moved["base"]);
    let last = rig.request(
        &mut ws,
        7,
        json!({"type": "snapshot.move", "name": "chorus", "to": 99}),
        "snapshot.moved",
    );
    assert_eq!(last["index"], 2, "past the end: the last place");
    assert_eq!(names(&last), ["Verse A", "Bridge", "chorus"]);
    for (id, to) in [(8, json!(-1)), (9, json!(1.5)), (10, json!("0"))] {
        let bad = rig.request(
            &mut ws,
            id,
            json!({"type": "snapshot.move", "name": "Bridge", "to": to}),
            "error",
        );
        assert_eq!(bad["code"], "bad-value", "{to}");
    }
    let unknown = rig.request(
        &mut ws,
        11,
        json!({"type": "snapshot.move", "name": "Coda", "to": 0}),
        "error",
    );
    assert_eq!(unknown["code"], "unknown-snapshot");
    rig.finish();
}

/// The tone project with a stepped control: `std.osc`'s `shape` (no kind,
/// whole range 0 to 3).
fn stepped_rig(name: &str, transport: Transport) -> Rig {
    let dir = std::env::temp_dir().join(format!(
        "signal-ui-stepped-source-{name}-{transport:?}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("project.toml"),
        common::TONE.replace(
            "[wiring]",
            "sh = { module = \"std.osc\", shape = 1 }\n\n[wiring]",
        ),
    )
    .unwrap();
    fs::write(
        dir.join(SNAPSHOTS_FILE),
        "schema_version = 1\n\n[snapshots.target]\n\"/a.freq\" = 330\n\"/sh.shape\" = 3\n\n[snapshots.back]\n\"/a.freq\" = 440\n",
    )
    .unwrap();
    rig(
        name,
        Options {
            transport,
            project: Some(dir),
            ..Options::default()
        },
    )
}

/// Parameter frames of `sub` (first frame, bases) until `done` accepts one,
/// collected in order.
fn samples(
    rig: &mut Rig,
    ws: &mut Ws,
    sub: u64,
    done: impl Fn(&[f64]) -> bool,
) -> Vec<(u64, Vec<f64>)> {
    let mut got = Vec::new();
    rig.wait(ws, "the end of the ramp", |message| {
        let frame = message.frame(3, sub)?;
        let bases: Vec<f64> = frame.f64s().chunks(2).map(|c| c[0]).collect();
        let end = done(&bases);
        got.push((frame.first, bases));
        end.then_some(())
    });
    got
}

/// ADR 0041 §10 (the owner's request of 2026-10-25): with a transition
/// time, a restore moves each continuous control to its value along a
/// linear ramp of that length, a stepped one switches at the start, and the
/// file holds the targets at once.
fn a_restore_moves_over_the_transition(transport: Transport) {
    let mut rig = stepped_rig("snapshot-transition", transport);
    let (mut ws, _) = rig.client();
    let set = rig.request(
        &mut ws,
        1,
        json!({"type": "snapshot.transition", "ms": 2000}),
        "snapshot.transition",
    );
    assert_eq!(set["ms"], 2000);
    // One documented key per message, in range.
    for (id, bad) in [
        (
            20,
            json!({"type": "snapshot.transition", "transitionMs": 5}),
        ),
        (21, json!({"type": "snapshot.transition", "ms": 60001})),
        (
            22,
            json!({"type": "snapshot.restore", "name": "target", "transitionMs": -1}),
        ),
    ] {
        let refused = rig.request(&mut ws, id, bad.clone(), "error");
        assert_eq!(refused["code"], "bad-value", "{bad}");
    }
    assert!(
        fs::read_to_string(rig.dir.join(SNAPSHOTS_FILE))
            .unwrap()
            .contains("transition_ms = 2000\n")
    );
    let sub = rig.request(
        &mut ws,
        2,
        json!({"type": "subscribe", "stream": "parameters", "addresses": ["/a.freq", "/sh.shape"], "rate": 60}),
        "subscribed",
    )["sub"]
        .as_u64()
        .unwrap();
    let restored = rig.request(
        &mut ws,
        3,
        json!({"type": "snapshot.restore", "name": "target"}),
        "snapshot.restored",
    );
    assert_eq!(restored["transitionMs"], 2000);
    let text = fs::read_to_string(rig.dir.join("project.toml")).unwrap();
    assert!(text.contains("freq = 330"), "the target at once: {text}");
    assert!(text.contains("shape = 3"), "{text}");
    let got = samples(&mut rig, &mut ws, sub, |b| b[0] == 330.0);
    let moving: Vec<&(u64, Vec<f64>)> = got
        .iter()
        .filter(|(_, b)| b[0] < 440.0 && b[0] > 330.0)
        .collect();
    assert!(moving.len() >= 2, "a ramp, not a step: {got:?}");
    for (_, b) in &moving {
        assert_eq!(b[1], 3.0, "the stepped control switched at the start");
    }
    // The ramp's slope: 110 Hz over 2000 ms at 48 kHz.
    let (f0, b0) = moving.first().unwrap();
    let (f1, b1) = moving.last().unwrap();
    if f1 > f0 {
        let slope = (b0[0] - b1[0]) / (*f1 - *f0) as f64;
        let expected = 110.0 / 96_000.0;
        assert!(
            (slope - expected).abs() < expected * 0.25,
            "slope {slope}, expected {expected}: {got:?}"
        );
    }
    rig.finish();
}

/// A restore during a transition starts each ramp from where the running
/// one is: no step back to the old value or on to the new one.
fn a_restore_mid_transition_starts_where_the_ramp_is(transport: Transport) {
    let mut rig = stepped_rig("snapshot-transition-mid", transport);
    let (mut ws, _) = rig.client();
    rig.request(
        &mut ws,
        1,
        json!({"type": "snapshot.transition", "ms": 2000}),
        "snapshot.transition",
    );
    let sub = rig.request(
        &mut ws,
        2,
        json!({"type": "subscribe", "stream": "parameters", "addresses": ["/a.freq"], "rate": 60}),
        "subscribed",
    )["sub"]
        .as_u64()
        .unwrap();
    rig.request(
        &mut ws,
        3,
        json!({"type": "snapshot.restore", "name": "target"}),
        "snapshot.restored",
    );
    // Halfway down, the other way.
    let before = samples(&mut rig, &mut ws, sub, |b| b[0] < 400.0);
    let (last_frame, last) = before.last().cloned().unwrap();
    assert!(last[0] > 330.0, "{before:?}");
    rig.request(
        &mut ws,
        4,
        json!({"type": "snapshot.restore", "name": "back"}),
        "snapshot.restored",
    );
    let after = samples(&mut rig, &mut ws, sub, |b| b[0] == 440.0);
    let rate = 110.0 / 96_000.0;
    let mut previous = (last_frame, last[0]);
    for (frame, b) in &after {
        let most = rate * frame.saturating_sub(previous.0) as f64 * 1.5 + 1.0;
        assert!(
            (b[0] - previous.1).abs() <= most,
            "a step from {previous:?} to {} at {frame}: {after:?}",
            b[0]
        );
        previous = (*frame, b[0]);
    }
    rig.finish();
}

crate::both!(
    a_restore_moves_over_the_transition,
    a_restore_mid_transition_starts_where_the_ramp_is,
    snapshots_are_moved_into_the_order,
);
