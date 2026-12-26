//! Lost results, their causes and mismatched data.

use signal_core::{
    Due, Frame, Inputs, InstanceAddress, LossCause, ModuleDescriptor, ModuleType, Outputs,
    PrepareContext, Primitive, Registry, StateOutputPrimitive, fnv1a64_words,
};
use signal_engine::{
    BoundaryLine, BoundaryOutcome, ControlSink, Engine, EngineConfig, EngineError, FaultReason,
    Injection, LogLine, RealtimeConfig, Scripted,
};
use signal_graph::{CompositeDef, Exports, build_plan};
use signal_output::{Driver, NullDriver, RenderError, realtime, render, render_blocks};

use super::common::{conn, inst};
use super::{BLOCK, LATENT, common, expected, mixed_plan, scripted_config};

// M2.7-5: the cause of a lost result. `test.lossy` (like `test.latent`, one
// block of 4) loses its odd blocks' results with the cause `mapping`, and
// forgets the cause in `miss`, as `lab.gpu_partials` does: a cause read
// after `miss` would be none.

const LOSSY: ModuleDescriptor = ModuleDescriptor {
    type_name: "test.lossy",
    ..LATENT
};

#[derive(Default)]
pub(super) struct Lossy {
    pub(super) frame: usize,
    pub(super) block: u64,
    pub(super) resolved: bool,
    pub(super) cause: Option<LossCause>,
}

impl StateOutputPrimitive for Lossy {
    fn describe() -> ModuleDescriptor {
        LOSSY
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {
        *self = Lossy::default();
    }
    fn reset(&mut self) {
        *self = Lossy::default();
    }
    fn due(&mut self) -> Due {
        self.cause = None;
        if self.frame != 0 || self.resolved || self.block.is_multiple_of(2) {
            self.resolved = true;
            return Due::Ready;
        }
        self.cause = Some(LossCause::Mapping);
        Due::Lost
    }
    fn miss(&mut self) {
        self.resolved = true;
        self.cause = None;
    }
    fn lost_cause(&self) -> Option<LossCause> {
        self.cause
    }
    fn result_words(&self) -> usize {
        1
    }
    fn delivered_result(&self) -> &[f32] {
        &[1.0]
    }
    fn emit(&self, outputs: &mut Outputs<'_>) {
        outputs.signal(0).fill(1.0);
    }
    fn absorb(&mut self, _inputs: &Inputs<'_>) {
        self.frame += 1;
        if self.frame == BLOCK {
            self.frame = 0;
            self.block += 1;
            self.resolved = false;
        }
    }
}

fn lossy_registry() -> Registry {
    let mut registry = common::registry();
    registry
        .register(ModuleType {
            descriptor: LOSSY,
            create: || Primitive::StateOutput(Box::new(Lossy::default())),
        })
        .unwrap();
    registry
}

fn lossy_plan(registry: &Registry) -> signal_graph::ExecutionPlan {
    let root = CompositeDef {
        seed: None,
        name: "project".to_owned(),
        instances: vec![
            inst("count", "test.frames"),
            inst("lat", "test.lossy"),
            inst("rec", "test.recorder"),
        ],
        connections: vec![conn("count.out", "lat.in"), conn("lat.out", "rec.alpha")],
        exports: Exports::default(),
        sleep: Vec::new(),
    };
    build_plan(&root, &[], registry, 1).unwrap()
}

/// The `late_result` lines of a render's log.
fn late_lines(log: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(log)
        .lines()
        .filter(|l| l.contains("late_result"))
        .map(str::to_owned)
        .collect()
}

/// The odd due frames below `frames`: the blocks `test.lossy` loses.
fn odd_due(frames: u64) -> Vec<u64> {
    (1..frames.div_ceil(BLOCK as u64))
        .filter(|m| m % 2 == 1)
        .map(|m| m * BLOCK as u64)
        .collect()
}

/// The cause of the `late_result` line at `frame`, as written: `none` when
/// the line has no cause; `None` when there is no such line.
fn cause_at(lines: &[String], frame: u64) -> Option<String> {
    let at = format!("\"frame\":{frame},");
    lines
        .iter()
        .find(|l| l.contains(&at))
        .map(|l| l.split("\"cause\":").nth(1).unwrap_or("none").to_owned())
}

/// Offline (`wait_due`): each lost result's fault line carries the cause
/// the module gave, read before `miss`.
#[test]
fn offline_a_lost_result_is_logged_with_its_cause() {
    let registry = lossy_registry();
    let mut engine = Engine::new(
        &lossy_plan(&registry),
        &registry,
        EngineConfig::new(48_000, 42),
        Vec::new(),
    )
    .unwrap();
    let r = render(&mut engine, 40).unwrap();
    let lines = late_lines(&r.log);
    assert_eq!(lines.len(), odd_due(40).len(), "{lines:#?}");
    for frame in odd_due(40) {
        assert_eq!(
            cause_at(&lines, frame).as_deref(),
            Some("\"mapping\"}"),
            "{lines:#?}"
        );
    }
}

#[derive(Default)]
pub(super) struct Causes {
    pub(super) faults: Vec<(u64, Option<LossCause>)>,
    pub(super) missed: Vec<(u64, Option<LossCause>)>,
}

impl ControlSink for Causes {
    fn log(&mut self, line: LogLine<'_>) {
        if let LogLine::Fault {
            frame,
            reason: FaultReason::LateResult,
            cause,
            ..
        } = line
        {
            self.faults.push((frame.0, cause));
        }
    }
    fn boundary(&mut self, line: BoundaryLine<'_>) {
        if let BoundaryOutcome::Missed { cause } = line.outcome {
            self.missed.push((line.frame.0, cause));
        }
    }
}

/// Real time (`due` once): the same cause on the fault line and on the
/// missed boundary outcome a session records.
#[test]
fn real_time_a_lost_result_is_logged_with_its_cause() {
    let registry = lossy_registry();
    let plan = lossy_plan(&registry);
    let mut config = RealtimeConfig::with_buffer(48_000, 42, 64);
    config.engine.threads = 2;
    let (runner, mut controller) = realtime(&plan, &registry, config).unwrap();
    let mut driver = NullDriver::new(48_000, 2, 3);
    driver.start(runner).unwrap();
    let mut causes = Causes::default();
    let frames = 1_000;
    driver.run(frames, || controller.poll(&mut causes)).unwrap();
    driver.stop().unwrap().unwrap();
    controller.poll(&mut causes);
    let want: Vec<(u64, Option<LossCause>)> = odd_due(frames)
        .into_iter()
        .map(|f| (f, Some(LossCause::Mapping)))
        .collect();
    assert_eq!(causes.faults, want);
    assert_eq!(causes.missed, want);
}

/// Exact replay: a recorded miss is logged with the recorded cause (not the
/// module's), and a recorded delivery the module now loses is logged with
/// the module's cause.
#[test]
fn exact_replay_logs_the_recorded_cause() {
    let registry = lossy_registry();
    let config = EngineConfig {
        scripted_boundaries: true,
        ..EngineConfig::new(48_000, 42)
    };
    let mut engine = Engine::new(&lossy_plan(&registry), &registry, config, Vec::new()).unwrap();
    let lat: InstanceAddress = "/lat".parse().unwrap();
    for m in 1..10u64 {
        let outcome = match m {
            1 => Scripted::Missed(Some(LossCause::DeviceLost)),
            2 => Scripted::Missed(None),
            _ => Scripted::Delivered {
                words: None,
                fnv1a64: None,
            },
        };
        engine
            .push_boundary(lat.clone(), Frame(4 * m), outcome)
            .unwrap();
    }
    let r = render(&mut engine, 40).unwrap();
    assert_eq!(engine.boundary_mismatches(), 0);
    let lines = late_lines(&r.log);
    assert_eq!(cause_at(&lines, 4).as_deref(), Some("\"device_lost\"}"));
    assert_eq!(cause_at(&lines, 8).as_deref(), Some("none"));
    assert_eq!(cause_at(&lines, 12).as_deref(), Some("\"mapping\"}"));
    assert_eq!(cause_at(&lines, 16), None, "an even block is delivered");
}

/// Two `test.mixed_latent` instances, `a` and `b`, on the frame counter.
fn two_latent_plan(registry: &Registry) -> signal_graph::ExecutionPlan {
    let root = CompositeDef {
        seed: None,
        name: "project".to_owned(),
        instances: vec![
            inst("count", "test.frames"),
            inst("a", "test.mixed_latent"),
            inst("b", "test.mixed_latent"),
            inst("rec", "test.recorder"),
        ],
        connections: vec![
            conn("count.out", "a.in"),
            conn("count.out", "b.in"),
            conn("a.out", "rec.alpha"),
            conn("b.out", "rec.zeta"),
        ],
        exports: Exports::default(),
        sleep: Vec::new(),
    };
    build_plan(&root, &[], registry, 1).unwrap()
}

/// The recorded delivery of a `test.mixed_latent` block m, awaited, with
/// the hash of the word it shows (`right`) or of another word.
fn awaited(m: u64, right: bool) -> Scripted {
    let word = expected((m * 4) as usize) as f32;
    let shown = if right { word } else { word + 0.5 };
    Scripted::Delivered {
        words: None,
        fnv1a64: Some(fnv1a64_words(&[shown])),
    }
}

/// C4: an exact replay keeps the earliest due block whose result differs
/// from its recorded hash, (frame, instance), the same at any thread count
/// and block size, across every block since it was last taken (here the
/// whole render, with no step between blocks); matching hashes are no
/// mismatch. A swap is refused while a mismatch is untaken.
#[test]
fn the_earliest_hash_mismatch_is_kept_for_any_k_and_threads() {
    let registry = common::latent_registry();
    let plan = two_latent_plan(&registry);
    let (a, b): (InstanceAddress, InstanceAddress) = ("/a".parse().unwrap(), "/b".parse().unwrap());
    for (threads, k) in [(1, 256), (1, 3), (4, 5), (4, 256)] {
        let mut engine =
            Engine::new(&plan, &registry, scripted_config(threads, k), Vec::new()).unwrap();
        for m in 1..10u64 {
            // `a` differs from block 5 on, `b` from block 3 on.
            engine
                .push_boundary(a.clone(), Frame(4 * m), awaited(m, m < 5))
                .unwrap();
            engine
                .push_boundary(b.clone(), Frame(4 * m), awaited(m, m < 3))
                .unwrap();
        }
        render(&mut engine, 40).unwrap();
        assert_eq!(engine.boundary_mismatches(), 0);
        let mut swap = engine.prepare_swap(&plan, &registry).unwrap();
        let next = engine.next_frame();
        assert_eq!(
            engine.commit_swap(&mut swap, next),
            Err(EngineError::MismatchNotTaken)
        );
        assert_eq!(
            engine.take_boundary_hash_mismatch(),
            Some((Frame(12), b.clone())),
            "{threads} threads, k = {k}"
        );
        assert_eq!(engine.take_boundary_hash_mismatch(), None);
        engine.commit_swap(&mut swap, next).unwrap();
    }

    // Every hash right: no mismatch.
    let mut engine = Engine::new(&plan, &registry, scripted_config(2, 7), Vec::new()).unwrap();
    for m in 1..10u64 {
        for instance in [&a, &b] {
            engine
                .push_boundary(instance.clone(), Frame(4 * m), awaited(m, true))
                .unwrap();
        }
    }
    render(&mut engine, 40).unwrap();
    assert_eq!(engine.take_boundary_hash_mismatch(), None);
}

/// C3: a recorded result shown in place of the device's is checked too:
/// against a wrong hash it is a mismatch, against its own none.
#[test]
fn injected_data_is_checked_against_its_hash() {
    let registry = common::latent_registry();
    let plan = mixed_plan(&registry, "polls");
    for (hash_of, mismatch) in [(7.0f32, None), (8.0, Some(Frame(4)))] {
        let mut engine =
            Engine::new(&plan, &registry, scripted_config(1, 256), Vec::new()).unwrap();
        engine
            .push_boundary(
                "/lat".parse().unwrap(),
                Frame(4),
                Scripted::Delivered {
                    words: Some(vec![7.0].into_boxed_slice()),
                    fnv1a64: Some(fnv1a64_words(&[hash_of])),
                },
            )
            .unwrap();
        render(&mut engine, 8).unwrap();
        assert_eq!(engine.boundary_unreproduced(), 0);
        assert_eq!(
            engine.take_boundary_hash_mismatch().map(|(f, _)| f),
            mismatch
        );
    }
}

/// auditor-1-003 (C4): a hash mismatch found before an engine failure in
/// the same segment is kept, on the calling thread and on the workers, so
/// that an exact replay reports it rather than the render error. The steps
/// are `replay_with`'s: take the mismatch before each block, and once more
/// after `render_blocks` returns, whether it failed or not. Before the fix
/// the failure exits returned before the segment's counters were merged,
/// and the mismatch was lost.
#[test]
fn a_mismatch_before_an_engine_failure_is_kept() {
    let registry = common::latent_registry();
    let plan = mixed_plan(&registry, "polls");
    for threads in [1, 4] {
        let mut engine =
            Engine::new(&plan, &registry, scripted_config(threads, 256), Vec::new()).unwrap();
        engine
            .push_boundary(
                "/lat".parse().unwrap(),
                Frame(4),
                Scripted::Delivered {
                    words: None,
                    fnv1a64: Some(0),
                },
            )
            .unwrap();
        // The recorder downstream of `/lat` fails the engine in the same
        // segment, after `/lat` showed its result.
        engine.inject(Injection::RefuseView("/rec".parse().unwrap()));
        let mut first = None;
        let rendered = render_blocks(&mut engine, 8, 256, |engine| {
            first = first.take().or(engine.take_boundary_hash_mismatch());
            Ok(None)
        });
        assert!(
            matches!(rendered, Err(RenderError::EngineFailed(_))),
            "{threads} threads: {:?}",
            rendered.err()
        );
        let first = first.or(engine.take_boundary_hash_mismatch());
        let (frame, module) = first.unwrap_or_else(|| panic!("{threads} threads: lost"));
        assert_eq!((frame, module.to_string()), (Frame(4), "/lat".to_owned()));
    }
}
