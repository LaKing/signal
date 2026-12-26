//! What is pushed to a running engine around its swaps.

use signal_core::{EventPayload, Frame};
use signal_engine::{
    EditFull, Engine, EngineConfig, EngineError, ExternalEvent, ExternalFull, InputDiscards,
    LogRecord,
};
use signal_output::{RenderError, render_with};

use super::common::{addr, conn, engine, ext, inst, inst_with, plan, port_addr, registry, scaled};
use super::{
    F, RATE, common, drain_lines, removal_plans, rich_connections, rich_events, rich_instances,
    rich_plan, run, swap_at,
};

/// M2-2: `render_with` records exactly what a hand-driven run of the same
/// swaps and pushed input records, sink inputs and log alike.
#[test]
fn render_with_records_swaps_and_pushed_input() {
    let (with, without) = removal_plans();
    let script = |engine: &mut Engine, frame: u64| {
        if frame == 3 {
            engine
                .push_external(ext(3, 1, "/pm.value", EventPayload::Set(0.25)))
                .unwrap();
            engine.push_suspend(addr("/o"), Frame(3)).unwrap();
        }
        if frame == 3 + F {
            swap_at(engine, &without, frame);
        }
    };

    let mut driven = engine(&with, RATE, vec![]);
    let reference = run(&mut driven, 20, script);

    let mut rendering = engine(&with, RATE, vec![]);
    let rendered = render_with(&mut rendering, 20, |engine| {
        script(engine, engine.next_frame().0);
        Ok(())
    })
    .unwrap();
    let audio: Vec<(u64, u64)> = rendered
        .samples
        .chunks(2)
        .map(|c| (c[0].to_bits(), c[1].to_bits()))
        .collect();
    assert_eq!(audio, reference.audio);
    let lines: String = reference
        .lines
        .concat()
        .iter()
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(String::from_utf8(rendered.log).unwrap(), lines);
    assert!(lines.contains(r#""type":"swap""#));
    assert_eq!(rendering.input_discards(), InputDiscards::default());
}

/// M2-2: a swap that drops the audio sink stops `render_with`; an error from
/// the caller's step stops it too.
#[test]
fn render_with_refuses_a_lost_sink_and_reports_edit_errors() {
    let (with, _) = removal_plans();
    let no_sink = plan(vec![inst("o", "test.osc")], vec![]);
    let mut engine_a = engine(&with, RATE, vec![]);
    let error = render_with(&mut engine_a, 10, |engine| {
        if engine.next_frame() == Frame(2) {
            swap_at(engine, &no_sink, 2);
        }
        Ok(())
    })
    .unwrap_err();
    assert!(
        matches!(&error, RenderError::SinkChanged { before, after, channels: 2 }
            if *before == addr("/rec") && after.is_empty()),
        "{error}"
    );

    let mut engine_b = engine(&with, RATE, vec![]);
    let error = render_with(&mut engine_b, 10, |engine| {
        engine.commit_swap(&mut engine.prepare_swap(&with, &registry())?, Frame(99))
    })
    .unwrap_err();
    assert!(
        matches!(error, RenderError::Edit(EngineError::SwapFrame { .. })),
        "{error}"
    );
}

/// AC7: the same plans, swap frames and pushed events give the same bytes;
/// pushing events (in advance, or frame by frame) gives what the up-front list
/// gives, with sequence numbers that do not increase with the frame.
#[test]
fn runs_are_deterministic_and_pushing_equals_up_front() {
    let a = rich_plan();
    let b = plan(
        vec![
            inst("c", "test.counter"),
            inst("p", "test.probe_add"),
            inst_with("t", "test.trigger", &[("period", 3.0)]),
            inst("n", "test.noise"),
            inst("o", "test.osc"),
            inst("alpha", "test.add"),
            inst("rec", "test.recorder"),
        ],
        vec![
            conn("t.out", "c.in"),
            conn("n.out", "rec.zeta"),
            conn("o.out", "alpha.a"),
            conn("p.out", "alpha.b"),
            conn("alpha.out", "rec.alpha"),
        ],
    );
    let scenario = |events: Vec<ExternalEvent>, mode: u8| {
        let pushed = mode > 0;
        let mut engine = engine(&a, RATE, if pushed { Vec::new() } else { events.clone() });
        let mut by_frame = events;
        by_frame.sort_by_key(|e| e.frame);
        if mode == 1 {
            for event in by_frame.drain(..) {
                engine.push_external(event).unwrap();
            }
        }
        let run = run(&mut engine, 60, |engine, frame| {
            if mode == 2 {
                while by_frame.first().is_some_and(|e| e.frame.0 == frame) {
                    engine.push_external(by_frame.remove(0)).unwrap();
                }
            }
            if frame == 22 {
                swap_at(engine, &b, frame);
            }
            if frame == 41 {
                swap_at(engine, &a, frame);
            }
        });
        assert_eq!(engine.input_discards(), InputDiscards::default());
        run
    };
    let upfront = scenario(rich_events(), 0);
    assert_eq!(scenario(rich_events(), 0), upfront);
    assert_eq!(scenario(rich_events(), 1), upfront);
    assert_eq!(scenario(rich_events(), 2), upfront);
    assert!(
        upfront.lines[20]
            .iter()
            .filter(|l| l.contains("external"))
            .count()
            >= 3
    );

    // Auditor-1's pair: a larger sequence number before a smaller one.
    let pair = || {
        vec![
            ext(0, 10, "/p.value", EventPayload::Set(0.25)),
            ext(1, 1, "/p.value", EventPayload::Set(0.75)),
        ]
    };
    assert_eq!(scenario(pair(), 1), scenario(pair(), 0));
    assert_eq!(scenario(pair(), 2), scenario(pair(), 0));
}

/// AC8: an event or edit stamped for a frame that has already run applies on
/// the next frame, and its record carries that effective frame.
#[test]
fn late_input_applies_on_the_next_frame() {
    let plan = rich_plan();
    let reference = {
        let mut engine = engine(
            &plan,
            RATE,
            vec![ext(10, 1, "/p.value", EventPayload::Set(0.75))],
        );
        engine.suspend(&addr("/d"), Frame(10)).unwrap();
        run(&mut engine, 20, |_, _| {})
    };
    let mut engine = engine(&plan, RATE, vec![]);
    let late = run(&mut engine, 20, |engine, frame| {
        if frame == 10 {
            engine
                .push_external(ext(3, 1, "/p.value", EventPayload::Set(0.75)))
                .unwrap();
            engine.push_suspend(addr("/d"), Frame(3)).unwrap();
        }
    });
    assert_eq!(late, reference);
    assert!(
        late.lines[10]
            .iter()
            .any(|l| l.contains(r#""frame":10,"target":"/p.value""#))
    );
    assert!(late.lines[10].contains(&r#"{"type":"suspend","frame":10,"address":"/d"}"#.to_owned()));
}

/// S5: fixed-capacity queues: a full queue hands the input back; an event
/// stamped before the last queued one takes its frame; unknown targets and
/// non-finite values are counted, not logged; targets resolve against the
/// plan running at the effective frame; used input is reclaimed.
#[test]
fn push_queues() {
    let one = plan(
        vec![
            inst("p", "test.probe_add"),
            inst("d", "test.dc"),
            inst("g", "test.dc"),
        ],
        vec![],
    );
    let two = plan(
        vec![
            inst("p", "test.probe_add"),
            inst("d", "test.dc"),
            inst("k2", "test.const"),
        ],
        vec![],
    );
    let config = EngineConfig {
        queue_capacity: 3,
        ..EngineConfig::new(RATE, 1)
    };
    let mut engine = Engine::new(&one, &registry(), config, Vec::new()).unwrap();

    // Full: the event and the address come back.
    for (frame, sequence) in [(5, 1), (2, 2), (6, 3)] {
        engine
            .push_external(ext(frame, sequence, "/p.value", EventPayload::Set(0.25)))
            .unwrap();
    }
    let extra = ext(7, 4, "/p.value", EventPayload::Set(0.5));
    assert_eq!(
        engine.push_external(extra.clone()),
        Err(ExternalFull(extra))
    );
    for frame in [1, 2, 4] {
        engine.push_suspend(addr("/g"), Frame(frame)).unwrap();
    }
    assert_eq!(
        engine.push_resume(addr("/g"), Frame(9)),
        Err(EditFull(addr("/g")))
    );

    let mut lines = Vec::new();
    for _ in 0..7 {
        engine.run_frame();
        lines.extend(drain_lines(&mut engine));
    }
    // Sequence 2, stamped 2 after one stamped 5, takes effect at 5.
    let events: Vec<_> = lines.iter().filter(|l| l.contains("/p.value")).collect();
    assert_eq!(events.len(), 3);
    assert!(events[0].contains(r#""frame":5"#) && events[0].contains(r#""sequence":1"#));
    assert!(events[1].contains(r#""frame":5"#) && events[1].contains(r#""sequence":2"#));
    // Three suspends of /g: one applies, two do not fit its state.
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.contains(r#""address":"/g""#))
            .count(),
        1
    );
    assert_eq!(
        engine.input_discards(),
        InputDiscards {
            unrouted: 0,
            invalid: 2
        }
    );

    // Used input occupies the queue until reclaimed.
    assert!(
        engine
            .push_external(ext(9, 5, "/p.value", EventPayload::Set(0.5)))
            .is_err()
    );
    assert_eq!(engine.reclaim_externals().count(), 3);
    assert_eq!(engine.reclaim_edits().count(), 3);

    // Unknown target and non-finite value: counted, not logged. An event for
    // an instance a later swap adds resolves; an edit for a removed one does
    // not.
    let next = engine.next_frame().0;
    engine
        .push_external(ext(next, 6, "/nope.in", EventPayload::Trigger))
        .unwrap();
    engine
        .push_external(ext(next, 7, "/p.value", EventPayload::Set(f64::NAN)))
        .unwrap();
    engine
        .push_external(ext(next + 1, 8, "/k2.value", EventPayload::Set(2.0)))
        .unwrap();
    engine.run_frame();
    assert!(drain_lines(&mut engine).is_empty());
    assert_eq!(
        engine.input_discards(),
        InputDiscards {
            unrouted: 1,
            invalid: 3
        }
    );
    engine.push_suspend(addr("/g"), Frame(next + 1)).unwrap();
    swap_at(&mut engine, &two, next + 1);
    engine.run_frame();
    assert_eq!(
        drain_lines(&mut engine),
        [
            format!(
                r#"{{"type":"swap","frame":{},"version":1,"plan_version":1}}"#,
                next + 1
            ),
            format!(
                r#"{{"type":"event","frame":{},"target":"/k2.value","payload":{{"set":2.0}},"source":{{"external":{{"sequence":8}}}}}}"#,
                next + 1
            ),
        ]
    );
    assert_eq!(engine.parameter(&port_addr("/k2.value")).unwrap().base, 2.0);
    assert_eq!(
        engine.input_discards(),
        InputDiscards {
            unrouted: 2,
            invalid: 3
        }
    );
}

/// S5: pushed and scheduled edits mix: a pushed edit need not come after a
/// scheduled future one, and once applied it is what `suspend` and `resume`
/// check against.
#[test]
fn pushed_and_scheduled_edits_mix() {
    let plan = plan(vec![inst("d", "test.dc"), inst("e", "test.dc")], vec![]);
    let mut engine = engine(&plan, RATE, vec![]);
    engine.suspend(&addr("/d"), Frame(50)).unwrap();
    engine.push_suspend(addr("/e"), Frame(5)).unwrap();
    engine.push_suspend(addr("/d"), Frame(10)).unwrap();
    engine.push_resume(addr("/d"), Frame(20)).unwrap();
    let mut lines = Vec::new();
    for _ in 0..60 {
        engine.run_frame();
        lines.extend(drain_lines(&mut engine));
    }
    assert_eq!(
        lines,
        [
            r#"{"type":"suspend","frame":5,"address":"/e"}"#,
            r#"{"type":"suspend","frame":10,"address":"/d"}"#,
            r#"{"type":"resume","frame":20,"address":"/d","discarded":0}"#,
            r#"{"type":"suspend","frame":50,"address":"/d"}"#,
        ]
    );
    // /e was suspended by a push: the scheduling check knows it.
    assert!(matches!(
        engine.suspend(&addr("/e"), Frame(70)),
        Err(EngineError::InvalidEdit { .. })
    ));
    engine.resume(&addr("/e"), Frame(70)).unwrap();
    assert_eq!(engine.input_discards(), InputDiscards::default());
}

/// M2.6-2 AC5 (ADR 0019 §2): on 4 threads, every segment on the workers,
/// swaps between the rich plan and a larger one (each swap's task graph is
/// built by `prepare_swap`, on the calling thread here as on the control
/// thread live) give the one-thread render bit for bit, and the engine's
/// worker pool is the one it started with: no thread is spawned by a swap.
#[test]
fn swaps_on_workers_rebuild_tasks_and_keep_the_pool() {
    let a = rich_plan();
    // The same instances and connections as `rich_plan`, plus `o2`.
    let b = {
        let mut connections = vec![scaled("o2.out", "zeta.c", 0.25)];
        connections.extend(rich_connections());
        let mut instances = rich_instances();
        instances.push(inst_with("o2", "test.osc", &[("freq", 330.0)]));
        plan(instances, connections)
    };
    let render = |threads: usize| {
        let config = common::config_threads(RATE, 42, threads);
        let mut engine = Engine::new(&a, &registry(), config, rich_events()).unwrap();
        let started = signal_engine::spawned_workers();
        let workers = engine.schedule_stats().workers;
        let mut swaps = 0;
        let rendered = signal_output::render_blocks(&mut engine, 2_000, 64, |engine| {
            let now = engine.next_frame().0;
            if now > 0 && now % 100 == 0 {
                let next = if swaps % 2 == 0 { &b } else { &a };
                let mut swap = engine.prepare_swap(next, &registry())?;
                engine.commit_swap(&mut swap, Frame(now))?;
                swaps += 1;
            }
            Ok(Some(Frame(now - now % 100 + 100)))
        })
        .unwrap();
        assert_eq!(engine.version(), 19);
        let stats = engine.schedule_stats();
        assert_eq!(stats.workers, workers);
        assert_eq!(signal_engine::spawned_workers(), started, "no swap spawns");
        (rendered.samples, rendered.log, stats)
    };
    let (samples, log, one) = render(1);
    let (parallel_samples, parallel_log, four) = render(4);
    assert_eq!(one.workers, 0);
    assert_eq!(four.workers, 3);
    assert!(
        four.parallel_segments > 0 && four.worker_tasks > 0,
        "{four:?}"
    );
    assert!(
        parallel_samples == samples,
        "the audio differs on 4 threads"
    );
    assert!(parallel_log == log, "the log differs on 4 threads");
}

/// `LogRecord::Swap` is public for real-time callers that keep records.
#[test]
fn swap_records_come_first_in_drain_order() {
    let plan = plan(vec![inst("p", "test.probe_add")], vec![]);
    let mut engine = engine(
        &plan,
        RATE,
        vec![ext(0, 1, "/p.value", EventPayload::Set(0.5))],
    );
    swap_at(&mut engine, &plan, 0);
    engine.run_frame();
    let mut records = Vec::new();
    engine.drain_log(&mut |r| records.push(*r));
    assert!(matches!(
        records.as_slice(),
        [
            LogRecord::Swap {
                frame: Frame(0),
                version: 1,
                plan_version: 1
            },
            LogRecord::Event { .. }
        ]
    ));
}
