//! Exact replay: what it refuses, and what it finds.

use std::fs;

use signal_core::{Frame, LossCause, fnv1a64_words};
use signal_project::session::{
    BoundaryKind, BoundaryReplay, Device, Here, Machine, ReplayError, ReplayOptions, Session,
    replay, replay_with,
};

use super::{
    PLAIN, Run, failing_registry, ideal, live, project, registry, registry_with, stored, written,
};

/// The re-review's finding (M2.7-8), with base APIs only: on another device
/// and without recorded data, an exact replay must fail, naming `--ideal`
/// and `--record-boundary-data`. On e0626cd it returned "exact" with 4 088
/// of 8 192 samples different.
#[test]
fn exact_replay_on_another_device_without_data_is_refused() {
    let registry = registry();
    let other = registry_with(true);
    let project = project(Some("test.latent"));
    let (_, _, recorder, _) = live(&project, &registry, PLAIN);
    let dir = written(&recorder, "audit-device-mismatch");
    let session = Session::load(&dir, &other).unwrap();
    let message = match replay(&session, &other, None, 1) {
        Err(error) => error.to_string(),
        Ok(_) => panic!("another device's results replayed as exact"),
    };
    assert!(
        message.contains("--ideal") && message.contains("--record-boundary-data"),
        "{message}"
    );
}

/// The unchecked `same_machine` eligibility (M2.7-8), with base APIs only:
/// a session recorded by another build, without data, must not replay as
/// exact. On e0626cd it did (the CLI only warned).
#[test]
fn exact_replay_on_another_build_without_data_is_refused() {
    let registry = registry();
    let (_, _, recorder, _) = live(&project(Some("test.latent")), &registry, PLAIN);
    let dir = written(&recorder, "another-build");
    let path = dir.join("session.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        with_line(
            &text,
            "signal_revision = ",
            "\"0000000000000000000000000000000000000000\"",
        ),
    )
    .unwrap();
    let session = Session::load(&dir, &registry).unwrap();
    assert!(
        replay(&session, &registry, None, 1).is_err(),
        "a session of another build replayed as exact without its data"
    );
}

/// `text` with the line starting with `key` set to `key` `value`.
fn with_line(text: &str, key: &str, value: &str) -> String {
    let changed: Vec<String> = text
        .lines()
        .map(|line| match line.starts_with(key) {
            true => format!("{key}{value}"),
            false => line.to_owned(),
        })
        .collect();
    assert!(changed.iter().any(|l| l.starts_with(key)), "{text}");
    changed.join("\n") + "\n"
}

/// C5 (AC2): another machine, recorded results to recompute: refused up
/// front with what differs and the ways out; `--trust-provenance` replays
/// (each result still checked) and the manifest says so. Another build given
/// as `here` is refused too. With data nothing is recomputed: no refusal,
/// no label.
#[test]
fn another_machine_is_refused_unless_trusted() {
    let registry = registry();
    let project = project(Some("test.latent"));
    let (played, _, recorder, _) = live(&project, &registry, PLAIN);
    let dir = written(&recorder, "another-machine");
    let path = dir.join("session.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, with_line(&text, "cpu_arch = ", "\"elsewhere\"")).unwrap();
    let session = Session::load(&dir, &registry).unwrap();
    match replay(&session, &registry, None, 1) {
        Err(error @ ReplayError::ProvenanceMismatch { .. }) => {
            let message = error.to_string();
            for part in [
                "CPU architecture",
                "elsewhere",
                "--trust-provenance",
                "--ideal",
            ] {
                assert!(message.contains(part), "{part}: {message}");
            }
        }
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("another machine replayed exactly"),
    }
    let trusted = ReplayOptions {
        threads: 1,
        trust_provenance: true,
        ..ReplayOptions::default()
    };
    let replayed = replay_with(&session, &registry, trusted).unwrap();
    assert_eq!(replayed.boundaries, BoundaryReplay::Exact);
    assert!(replayed.trusted_provenance);
    assert_eq!(stored(&replayed), played);
    let json = serde_json::to_value(replayed.render.manifest(Default::default())).unwrap();
    assert_eq!(json["trust_provenance"], true);

    // Another build, as the caller describes where it replays.
    let session = Session::load(&written(&recorder, "another-build-here"), &registry).unwrap();
    let mut build = session.provenance.clone();
    build.signal_revision = "another".to_owned();
    let here = ReplayOptions {
        threads: 1,
        here: Some(Here {
            build,
            machine: Machine::here(Vec::new()),
        }),
        ..ReplayOptions::default()
    };
    assert!(matches!(
        replay_with(&session, &registry, here),
        Err(ReplayError::ProvenanceMismatch { .. })
    ));

    // With data for every delivery: nothing to recompute, nothing refused.
    let data = Run {
        data: true,
        data_queue: 4096,
        ..PLAIN
    };
    let (played, _, recorder, _) = live(&project, &registry, data);
    let dir = written(&recorder, "another-machine-data");
    let path = dir.join("session.toml");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, with_line(&text, "cpu_arch = ", "\"elsewhere\"")).unwrap();
    let session = Session::load(&dir, &registry).unwrap();
    let replayed = replay(&session, &registry, None, 1).unwrap();
    assert!(!replayed.trusted_provenance);
    assert_eq!(stored(&replayed), played);
    let json = serde_json::to_value(replayed.render.manifest(Default::default())).unwrap();
    assert!(json.get("trust_provenance").is_none(), "{json}");
}

/// auditor-1-002: the first block whose result differs is the cause, and it
/// is reported even when a later block's result is then lost (which alone
/// would be `Unreproduced`, exit 1): `ReplayMismatch` at frame 8, exit 2.
#[test]
fn the_first_mismatch_wins_over_a_later_lost_result() {
    let registry = registry();
    let failing = failing_registry();
    let (_, _, recorder, _) = live(&project(Some("test.latent")), &registry, PLAIN);
    let session = Session::load(&written(&recorder, "mismatch-then-lost"), &failing).unwrap();
    match replay(&session, &failing, None, 1) {
        Err(ReplayError::ReplayMismatch { module, block }) => {
            assert_eq!((module.to_string(), block), ("/lat".to_owned(), Frame(8)));
        }
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("replayed exactly"),
    }
}

/// C1, C2: every delivered outcome is recorded with the FNV-1a 64 of the
/// result it showed (here equal to its recorded data's), and the session
/// records the machine: this CPU architecture and the devices the driver
/// names, read back as written.
#[test]
fn deliveries_are_hashed_and_the_machine_is_recorded() {
    let registry = registry();
    let data = Run {
        data: true,
        data_queue: 4096,
        ..PLAIN
    };
    let (_, _, mut recorder, _) = live(&project(Some("test.latent")), &registry, data);
    let boundaries = recorder.boundaries().unwrap().clone();
    let mut delivered = 0;
    for record in &boundaries.records {
        if let BoundaryKind::Delivered { words, fnv1a64 } = &record.outcome {
            let words = words.as_deref().unwrap();
            assert_eq!(
                *fnv1a64,
                Some(fnv1a64_words(words)),
                "frame {}",
                record.frame.0
            );
            delivered += 1;
        }
    }
    assert!(delivered > 0);
    let device = Device {
        backend: "Metal".to_owned(),
        name: "Apple M5 Max".to_owned(),
        vendor: 0,
        device_id: 0,
        driver: String::new(),
        driver_info: String::new(),
    };
    recorder.set_devices(vec![device.clone()]);
    let dir = written(&recorder, "machine");
    let text = fs::read_to_string(dir.join("session.toml")).unwrap();
    assert!(
        text.contains(&format!("cpu_arch = \"{}\"", std::env::consts::ARCH)),
        "{text}"
    );
    let lines = fs::read_to_string(dir.join("boundaries.jsonl")).unwrap();
    assert_eq!(
        lines.matches("\"fnv1a64\":\"").count(),
        delivered,
        "{lines}"
    );
    let session = Session::load(&dir, &registry).unwrap();
    assert_eq!(session.machine, Some(Machine::here(vec![device])));
    assert_eq!(session.boundaries, Some(boundaries));
}

/// C3: recorded data is the result the run hashed; a line whose hash does
/// not match its words in `boundary-data.f32` is an error at that line.
#[test]
fn recorded_data_must_match_its_hash() {
    let registry = registry();
    let data = Run {
        data: true,
        data_queue: 4096,
        ..PLAIN
    };
    let (_, _, recorder, _) = live(&project(Some("test.latent")), &registry, data);
    let dir = written(&recorder, "data-hash");
    let path = dir.join("boundaries.jsonl");
    let text = fs::read_to_string(&path).unwrap();
    let at = text.find("\"fnv1a64\":\"").unwrap() + "\"fnv1a64\":\"".len();
    let mut changed = text.clone();
    changed.replace_range(at..at + 16, "0123456789abcdef");
    assert_ne!(changed, text);
    fs::write(&path, changed).unwrap();
    let error = match Session::load(&dir, &registry) {
        Err(error) => error.to_string(),
        Ok(_) => panic!("data that does not match its hash loaded"),
    };
    assert!(
        error.contains("boundaries.jsonl:") && error.contains("FNV-1a 64"),
        "{error}"
    );
}

/// C3 / C6: a record lost to a full queue is detected, the session says it
/// is incomplete, and exact replay fails with a clear error; `--ideal`
/// still renders, labelled. Three ways to lose one: the log queue, the
/// boundary-data queue, and a final runner status that never arrived.
#[test]
fn a_lost_record_fails_exact_replay() {
    let registry = registry();
    let project = project(Some("test.latent"));
    let cases = [
        (
            "log",
            Run {
                log: Some(2),
                ..PLAIN
            },
        ),
        (
            "data",
            Run {
                data: true,
                data_queue: 1,
                ..PLAIN
            },
        ),
        (
            "status",
            Run {
                final_poll: false,
                ..PLAIN
            },
        ),
    ];
    for (name, run) in cases {
        let (_, _, recorder, _) = live(&project, &registry, run);
        let boundaries = recorder.boundaries().unwrap();
        assert!(!boundaries.complete, "{name}");
        let dir = written(&recorder, &format!("lost-{name}"));
        let text = fs::read_to_string(dir.join("session.toml")).unwrap();
        assert!(text.contains("complete = false"), "{name}: {text}");
        let session = Session::load(&dir, &registry).unwrap();
        let error = match replay(&session, &registry, None, 1) {
            Err(error @ ReplayError::IncompleteBoundaries { .. }) => error.to_string(),
            Err(other) => panic!("{name}: {other}"),
            Ok(_) => panic!("{name}: an incomplete session replayed exactly"),
        };
        assert!(
            error.contains("incomplete") && error.contains("--ideal"),
            "{name}: {error}"
        );
        let ideal = replay_with(&session, &registry, ideal(None)).unwrap();
        assert!(ideal.render.ideal, "{name}");
    }
}

/// M2.7-5: a missed line may carry the cause of a lost result. It is
/// written, read back, and logged by the exact replay on that block's
/// `late_result` line; the other lines keep no cause. An unknown cause, or
/// a cause on a delivered line, is an error at its line.
#[test]
fn a_recorded_cause_round_trips_and_replays_and_a_bad_one_is_refused() {
    let registry = registry();
    let (_, _, mut recorder, _) = live(&project(Some("test.latent")), &registry, PLAIN);
    let mut boundaries = recorder.boundaries().unwrap().clone();
    let first = boundaries
        .records
        .iter_mut()
        .find(|r| matches!(r.outcome, BoundaryKind::Missed(None)))
        .unwrap();
    first.outcome = BoundaryKind::Missed(Some(LossCause::DeviceLost));
    let frame = first.frame.0;
    recorder.set_boundaries(boundaries.clone());
    let dir = written(&recorder, "cause");
    let text = fs::read_to_string(dir.join("boundaries.jsonl")).unwrap();
    assert_eq!(
        text.matches(",\"cause\":\"device_lost\"}").count(),
        1,
        "{text}"
    );
    let session = Session::load(&dir, &registry).unwrap();
    assert_eq!(
        session.boundaries.as_ref().map(|b| &b.records),
        Some(&boundaries.records)
    );
    let replayed = replay(&session, &registry, None, 1).unwrap();
    assert_eq!(replayed.boundaries, BoundaryReplay::Exact);
    let log = String::from_utf8(replayed.render.log.clone()).unwrap();
    let late: Vec<&str> = log.lines().filter(|l| l.contains("late_result")).collect();
    assert_eq!(late.len() as u64, boundaries.missed);
    for line in late {
        let has = line.contains(",\"cause\":\"device_lost\"}");
        assert_eq!(has, line.contains(&format!("\"frame\":{frame},")), "{line}");
    }

    for (name, from, to) in [
        (
            "unknown",
            "\"outcome\":\"missed\"}",
            "\"outcome\":\"missed\",\"cause\":\"gremlins\"}",
        ),
        (
            "on-delivered",
            "\"outcome\":\"delivered\"",
            "\"outcome\":\"delivered\",\"cause\":\"mapping\"",
        ),
    ] {
        let dir = written(&recorder, &format!("cause-{name}"));
        let path = dir.join("boundaries.jsonl");
        let text = fs::read_to_string(&path).unwrap();
        let changed = text.replacen(from, to, 1);
        assert_ne!(changed, text, "{name}");
        fs::write(&path, changed).unwrap();
        let error = match Session::load(&dir, &registry) {
            Err(error) => error.to_string(),
            Ok(_) => panic!("{name}: loaded"),
        };
        assert!(
            error.contains("boundaries.jsonl:") && error.contains("cause"),
            "{name}: {error}"
        );
    }
}

/// An exact replay refuses frames past the recorded end, which were never
/// played; `--ideal` renders them.
#[test]
fn exact_replay_refuses_frames_past_the_recorded_end() {
    let registry = registry();
    let (_, _, recorder, _) = live(&project(Some("test.latent")), &registry, PLAIN);
    let dir = written(&recorder, "past-end");
    let session = Session::load(&dir, &registry).unwrap();
    let end = session.frames.unwrap();
    assert!(replay(&session, &registry, Some(end), 1).is_ok());
    match replay(&session, &registry, Some(end + 256), 1) {
        Err(error @ ReplayError::BeyondRecordedEnd { .. }) => {
            let message = error.to_string();
            assert!(message.contains("--ideal"), "{message}");
        }
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("an exact replay rendered past the recorded end"),
    }
    let ideal = replay_with(&session, &registry, ideal(Some(end + 256))).unwrap();
    assert_eq!(ideal.render.frames, end + 256);
}
