//! Meters, scopes, vectors and parameters streamed.

use std::fs;

use serde_json::{Value, json};
use signal_ui::frames::{METERS, PARAMETERS, SCOPE, VECTOR};

use super::common::{Options, Transport, receive, rig, send};
use super::{common, find, with_id};

fn meters_and_a_scope_stream_arrive(transport: Transport) {
    let mut rig = rig(
        "streams",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let meters = rig.request(
        &mut ws,
        1,
        json!({"type": "subscribe", "stream": "meters", "rate": 30}),
        "subscribed",
    );
    let sub = meters["sub"].as_u64().unwrap();
    for _ in 0..3 {
        let frame = rig.wait(&mut ws, "a meter frame", |got| got.frame(METERS, sub));
        assert_eq!(frame.version, 1);
        assert_eq!(frame.count, 2);
        let levels = frame.f32s();
        assert!(levels[0] > 0.0 && levels[0] <= 1.0, "peak {levels:?}");
        assert!(levels[1] > 0.0, "rms {levels:?}");
    }
    let scope = rig.request(
        &mut ws,
        2,
        json!({"type": "subscribe", "stream": "scope", "port": "/a.out", "rate": 4800}),
        "subscribed",
    );
    assert_eq!(scope["decimation"], 10);
    let sub = scope["sub"].as_u64().unwrap();
    let first = rig.wait(&mut ws, "a scope frame", |got| got.frame(SCOPE, sub));
    let second = rig.wait(&mut ws, "a second scope frame", |got| got.frame(SCOPE, sub));
    assert_eq!(first.extra, 10);
    assert_eq!(first.count, 256);
    assert_eq!(first.first % 10, 0, "points at multiples of the decimation");
    assert_eq!(second.first, first.first + 256 * 10, "consecutive blocks");
    let points = first.f32s();
    assert!(points.iter().all(|p| p.abs() <= 1.0));
    assert!(
        points.iter().any(|p| p.abs() > 0.5),
        "a sine at full scale: {points:?}"
    );
    // Only signal outputs can be scoped.
    let refused = rig.request(
        &mut ws,
        3,
        json!({"type": "subscribe", "stream": "scope", "port": "/out.gain", "rate": 4800}),
        "error",
    );
    assert_eq!(refused["code"], "not-a-signal-output");
    let gone = rig.request(
        &mut ws,
        4,
        json!({"type": "unsubscribe", "sub": sub}),
        "unsubscribed",
    );
    assert_eq!(gone["sub"], sub);
    rig.finish();
}

/// M2.8-7: a vector stream of the visual membrane arrives as frames of kind
/// 4, one per snapshot, its 256 rows at multiples of the decimation (a whole
/// number of the port's 800-frame ticks); describe gives the slots and the
/// shape; a signal output, a too-fast rate and a ninth slot are refused.
fn vector_streams_arrive(transport: Transport) {
    let mut rig = rig(
        "vectors",
        Options {
            transport,
            project: Some(common::root().join("projects/physical-av")),
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let d = rig.request(&mut ws, 1, json!({"type": "describe"}), "describe");
    assert_eq!(d["vectors"], json!({"slots": 8, "maxRows": 512}));
    let z = find(
        &find(&d["instances"], "/membrane_v")["ports"],
        "/membrane_v.z",
    );
    assert_eq!(
        (z["shape"].clone(), z["rate"].clone()),
        (json!({"vector": 256}), json!(800))
    );
    let reply = rig.request(
        &mut ws,
        2,
        json!({"type": "subscribe", "stream": "vector", "port": "/membrane_v.z", "rate": 30}),
        "subscribed",
    );
    assert_eq!(
        (reply["rows"].clone(), reply["decimation"].clone()),
        (json!(256), json!(1600))
    );
    let sub = reply["sub"].as_u64().unwrap();
    let first = rig.wait(&mut ws, "a vector frame", |got| got.frame(VECTOR, sub));
    let second = rig.wait(&mut ws, "a second vector frame", |got| {
        got.frame(VECTOR, sub)
    });
    assert_eq!((first.count, first.extra), (256, 1600));
    assert_eq!(
        first.first % 1600,
        0,
        "snapshots on multiples of the decimation"
    );
    assert_eq!(second.first, first.first + 1600);
    assert!(first.f32s().iter().all(|x| x.is_finite()));
    // At most the tick rate: 60 per second, every tick.
    let fast = rig.request(
        &mut ws,
        3,
        json!({"type": "subscribe", "stream": "vector", "port": "/sparks.life", "rate": 1000}),
        "subscribed",
    );
    assert_eq!(fast["decimation"], 800);
    let refused = rig.request(
        &mut ws,
        4,
        json!({"type": "subscribe", "stream": "vector", "port": "/membrane_a.out", "rate": 60}),
        "error",
    );
    assert_eq!(refused["code"], "not-a-vector-output");
    for id in 5..11 {
        rig.request(
            &mut ws,
            id,
            json!({"type": "subscribe", "stream": "vector", "port": "/bodies.bodies"}),
            "subscribed",
        );
    }
    let full = rig.request(
        &mut ws,
        11,
        json!({"type": "subscribe", "stream": "vector", "port": "/bodies.bodies"}),
        "error",
    );
    assert_eq!(full["code"], "no-vector-slot");
    let gone = rig.request(
        &mut ws,
        12,
        json!({"type": "unsubscribe", "sub": sub}),
        "unsubscribed",
    );
    assert_eq!(gone["sub"], sub);
    rig.request(
        &mut ws,
        13,
        json!({"type": "subscribe", "stream": "vector", "port": "/bodies.bodies"}),
        "subscribed",
    );
    rig.finish();
}

/// Finding auditor-1-007 and auditor-2-vector-rearm-keeps-subscription-rows:
/// a swap that retypes the subscribed port's instance to a vector of
/// another width is told to the client (`vector.reshaped` with the new
/// `rows`), and the stream carries the new width from then on.
fn a_vector_stream_follows_a_swap_that_changes_its_width(transport: Transport) {
    let mut rig = rig(
        "vector-reshape",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let path = rig.dir.join("project.toml");
    let tone = fs::read_to_string(&path).unwrap();
    let with = |module: &str| {
        tone.replace(
            "out = { module",
            &format!("v = {{ module = \"{module}\" }}\nout = {{ module"),
        )
    };
    fs::write(&path, with("std.particles")).unwrap();
    rig.wait(&mut ws, "the particles", |got| {
        got.of("describe")
            .filter(|d| d["instances"].to_string().contains("/v.vel"))
            .cloned()
    });
    let reply = rig.request(
        &mut ws,
        1,
        json!({"type": "subscribe", "stream": "vector", "port": "/v.vel"}),
        "subscribed",
    );
    assert_eq!(reply["rows"], 128);
    let sub = reply["sub"].as_u64().unwrap();
    let first = rig.wait(&mut ws, "a vector frame", |got| got.frame(VECTOR, sub));
    assert_eq!(first.count, 128);
    fs::write(&path, with("std.body2d")).unwrap();
    let reshaped = rig.wait(&mut ws, "vector.reshaped", |got| {
        got.of("vector.reshaped").cloned()
    });
    assert_eq!(
        (reshaped["sub"].as_u64(), reshaped["rows"].clone()),
        (Some(sub), json!(12))
    );
    let after = rig.wait(&mut ws, "a frame of 12 rows", |got| {
        got.frame(VECTOR, sub).filter(|f| f.count == 12)
    });
    assert_eq!(after.f32s().len(), 12);
    rig.finish();
}

/// M2.9-1b: `describe` gives the free scope slots, and `scopes` is pushed
/// whenever their count changes, with the time since it last rose.
fn the_free_scope_count_is_described_and_pushed(transport: Transport) {
    let mut rig = rig(
        "scopes-free",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let d = rig.request(&mut ws, 1, json!({"type": "describe"}), "describe");
    assert_eq!(d["scopes"]["free"], 8);
    assert_eq!(
        d["scopes"]["sinceFreedMs"],
        Value::Null,
        "nothing freed yet"
    );
    let scope = rig.request(
        &mut ws,
        2,
        json!({"type": "subscribe", "stream": "scope", "port": "/a.out", "rate": 4800}),
        "subscribed",
    );
    let taken = rig.wait(&mut ws, "scopes after a subscribe", |got| {
        got.of("scopes").filter(|s| s["free"] == 7).cloned()
    });
    assert_eq!(taken["slots"], 8);
    rig.request(
        &mut ws,
        3,
        json!({"type": "unsubscribe", "sub": scope["sub"]}),
        "unsubscribed",
    );
    let freed = rig.wait(&mut ws, "scopes after an unsubscribe", |got| {
        got.of("scopes").filter(|s| s["free"] == 8).cloned()
    });
    assert!(freed["sinceFreedMs"].as_u64().unwrap() < 1000, "{freed}");
    rig.finish();
}

/// M2.9-1b (auditor-1-net-free-count-priority): a slot taken, a scope
/// refused and a slot released in one host step leave the free count as it
/// was, and `scopes` is still pushed with the release's age, so a schematic
/// waits CLAIM_MS from that release before taking it.
fn a_release_masked_by_a_claim_still_restarts_the_release_age(transport: Transport) {
    let mut rig = rig(
        "scopes-masked",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let scope = json!({"type": "subscribe", "stream": "scope", "port": "/a.out", "rate": 4800});
    let mut subs = Vec::new();
    for id in 1..=7 {
        let reply = rig.request(&mut ws, id, scope.clone(), "subscribed");
        subs.push(reply["sub"].clone());
    }
    rig.wait(&mut ws, "scopes with one slot free", |got| {
        got.of("scopes").filter(|s| s["free"] == 1).cloned()
    });
    // One batch: the last slot taken, a scope refused, a slot released.
    send(&mut ws, with_id(&scope, 8));
    send(&mut ws, with_id(&scope, 9));
    send(
        &mut ws,
        json!({"type": "unsubscribe", "id": 10, "sub": subs[0]}),
    );
    std::thread::sleep(std::time::Duration::from_millis(200));
    let mut refused = false;
    let pushed = rig.wait(&mut ws, "scopes after the batch", |got| {
        if got
            .of("error")
            .is_some_and(|e| e["code"] == "no-scope-slot")
        {
            refused = true;
        }
        got.of("scopes").filter(|s| s.get("id").is_none()).cloned()
    });
    assert!(refused, "the second subscribe was refused");
    assert_eq!(pushed["free"], 1, "as it was before the batch");
    assert!(
        pushed["sinceFreedMs"].as_u64().is_some_and(|ms| ms < 1000),
        "the release's age, not an older one: {pushed}"
    );
    rig.finish();
}

/// ADR 0051 test 9 (docs/benchmarks.md): a `parameters` stream sends its
/// first frame, then a frame only when a value changed, and at least once
/// a second when none did (it no longer repeats unchanged values 60 times a
/// second); a change is sent at the next interval.
fn a_parameters_stream_sends_only_changes_and_a_keep_alive(transport: Transport) {
    let mut rig = rig(
        "params-changes",
        Options {
            transport,
            ..Options::default()
        },
    );
    let (mut ws, _) = rig.client();
    let sub = rig.request(
        &mut ws,
        1,
        json!({"type": "subscribe", "stream": "parameters", "addresses": ["/out.gain"], "rate": 60}),
        "subscribed",
    )["sub"]
        .as_u64()
        .unwrap();
    rig.wait_base(&mut ws, sub, 0.5);
    // 1.5 s of an unchanged value: one or two keep-alive frames, never 90.
    let mut frames = Vec::new();
    let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    while std::time::Instant::now() < until {
        rig.pump();
        while let Some(got) = receive(&mut ws) {
            if let Some(frame) = got.frame(PARAMETERS, sub) {
                frames.push(frame.f64s());
            }
        }
    }
    assert!(
        (1..=2).contains(&frames.len()),
        "keep-alive frames only: {frames:?}"
    );
    assert!(frames.iter().all(|f| f[0] == 0.5));
    // A change is sent at once (within the next intervals).
    let asked = std::time::Instant::now();
    rig.request(
        &mut ws,
        2,
        json!({"type": "set", "address": "/out.gain", "value": 0.25}),
        "ack",
    );
    rig.wait_base(&mut ws, sub, 0.25);
    assert!(
        asked.elapsed() < std::time::Duration::from_millis(900),
        "sent with the change, not with the keep-alive: {:?}",
        asked.elapsed()
    );
    rig.finish();
}

crate::both!(
    the_free_scope_count_is_described_and_pushed,
    a_release_masked_by_a_claim_still_restarts_the_release_age,
    a_parameters_stream_sends_only_changes_and_a_keep_alive,
    meters_and_a_scope_stream_arrive,
    vector_streams_arrive,
    a_vector_stream_follows_a_swap_that_changes_its_width,
);
