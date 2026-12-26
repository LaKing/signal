//! What the public API cannot reach: a swap refused at its commit, and a
//! full return queue (both ruled out by construction).

use signal_core::{EventPayload, Frame, PortAddress, Registry};
use signal_graph::ExecutionPlan;

use super::messages::{CommandId, ControlError, ControlSink, Outcome, Report, SentCommand, Stamp};
use super::runner::Runner;
use super::{RealtimeConfig, realtime};
use crate::engine::Engine;
use crate::log::InstanceId;
use crate::sink::SinkOutput;

use signal_core::{
    DirectPrimitive, Direction, Feedthrough, Inputs, ModuleDescriptor, ModuleType, Outputs,
    PortDescriptor, PortKind, PortShape, PrepareContext, Primitive, RateDivisor, SinkKind,
};
use signal_graph::{CompositeDef, ConnectionDef, Exports, InstanceDef, build_plan};

const fn port(name: &'static str, direction: Direction) -> PortDescriptor {
    PortDescriptor {
        name,
        direction,
        shape: PortShape::Signal,
        rate: RateDivisor::ONE,
        kind: PortKind::Audio,
        unit: None,
        range: None,
    }
}

const HALF_PORTS: &[PortDescriptor] = &[port("out", Direction::Out)];
const SINK_PORTS: &[PortDescriptor] = &[port("l", Direction::In)];

/// `out` = 0.5.
#[derive(Default)]
struct Half;

impl DirectPrimitive for Half {
    fn describe() -> ModuleDescriptor {
        ModuleDescriptor {
            type_name: "unit.half",
            doc: "0.5",
            ports: HALF_PORTS,
            parameters: &[],
            feedthrough: Feedthrough::Direct,
            sink: None,
            source: None,
            latency: None,
            reproducibility: signal_core::Reproducibility::BitExact,
            category: None,
        }
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {}
    fn reset(&mut self) {}
    fn process(&mut self, _inputs: &Inputs<'_>, outputs: &mut Outputs<'_>) {
        outputs.signal(0).fill(0.5);
    }
}

/// A sink with one input.
#[derive(Default)]
struct Sink;

impl DirectPrimitive for Sink {
    fn describe() -> ModuleDescriptor {
        ModuleDescriptor {
            type_name: "unit.sink",
            doc: "sink",
            ports: SINK_PORTS,
            parameters: &[],
            feedthrough: Feedthrough::Direct,
            sink: Some(SinkKind::Audio),
            source: None,
            latency: None,
            reproducibility: signal_core::Reproducibility::BitExact,
            category: None,
        }
    }
    fn prepare(&mut self, _ctx: &PrepareContext) {}
    fn reset(&mut self) {}
    fn process(&mut self, _inputs: &Inputs<'_>, _outputs: &mut Outputs<'_>) {}
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .register(ModuleType {
            descriptor: Half::describe(),
            create: || Primitive::Direct(Box::new(Half)),
        })
        .unwrap();
    registry
        .register(ModuleType {
            descriptor: Sink::describe(),
            create: || Primitive::Direct(Box::new(Sink)),
        })
        .unwrap();
    registry
}

fn plan(version: u64) -> ExecutionPlan {
    let instance = |name: &str, module: &str| InstanceDef {
        name: name.to_owned(),
        module: module.to_owned(),
        parameters: Default::default(),
        scope: None,
    };
    let root = CompositeDef {
        seed: None,
        name: "root".to_owned(),
        instances: vec![instance("half", "unit.half"), instance("out", "unit.sink")],
        connections: vec![ConnectionDef {
            from: "half.out".to_owned(),
            to: "out.l".to_owned(),
            scale: None,
        }],
        exports: Exports::default(),
        sleep: Vec::new(),
    };
    build_plan(&root, &[], &registry(), version).unwrap()
}

/// Writes the first sink's first input, frame by frame, to `out`.
struct Capture<'a> {
    out: &'a mut [f32],
    at: usize,
    sink: Option<InstanceId>,
}

impl SinkOutput for Capture<'_> {
    fn bind(&mut self, engine: &Engine) -> bool {
        self.sink = engine.sinks().next().map(|sink| sink.id);
        self.sink.is_some()
    }

    fn block(&mut self, engine: &Engine, frames: usize) {
        for f in 0..frames {
            let x = self.sink.and_then(|s| engine.sink_input_at(s, 0, f));
            if let Some(out) = self.out.get_mut(self.at) {
                *out = x.unwrap_or(0.0) as f32;
            }
            self.at += 1;
        }
    }
}

/// One callback of `out.len()` frames into `out`.
fn process(runner: &mut Runner, out: &mut [f32]) {
    let frames = out.len();
    let mut capture = Capture {
        out,
        at: 0,
        sink: None,
    };
    // A fresh output: bound here, since the runner binds only its first.
    capture.bind(runner.engine());
    runner.process(frames, &mut capture);
}

/// Records the order of the calls it receives.
#[derive(Default)]
struct Calls(Vec<&'static str>);

impl SinkOutput for Calls {
    fn bind(&mut self, _engine: &Engine) -> bool {
        self.0.push("bind");
        true
    }

    fn block(&mut self, _engine: &Engine, _frames: usize) {
        self.0.push("block");
    }
}

/// The sink handoff's contract (ADR 0022): `bind` comes before the
/// first block, once, and not again without a swap.
#[test]
fn the_runner_binds_its_output_before_the_first_block() {
    let (mut runner, _controller) =
        realtime(&plan(0), &registry(), RealtimeConfig::new(1_000, 1)).unwrap();
    let mut calls = Calls::default();
    assert_eq!(runner.process(8, &mut calls), 8);
    assert_eq!(calls.0.first(), Some(&"bind"), "{:?}", calls.0);
    assert!(
        calls.0.iter().skip(1).all(|&c| c == "block"),
        "{:?}",
        calls.0
    );
    let mut later = Calls::default();
    runner.process(8, &mut later);
    assert!(later.0.iter().all(|&c| c == "block"), "{:?}", later.0);
}

#[derive(Default)]
struct Reports(Vec<Report>);

impl ControlSink for Reports {
    fn report(&mut self, report: &Report, _command: &SentCommand) {
        self.0.push(*report);
    }
}

/// A swap the engine refuses at its commit is reported refused, its box
/// comes back, and the Controller sends no further swap.
#[test]
fn a_refused_commit_desynchronises_the_controller() {
    let (mut runner, mut controller) =
        realtime(&plan(0), &registry(), RealtimeConfig::new(1_000, 1)).unwrap();
    // Prepared at a version the engine is not at: refused as stale.
    controller.target.version += 1;
    controller.swap(&plan(1), Stamp::At(Frame(2))).unwrap();
    let mut out = [0.0f32; 8];
    process(&mut runner, &mut out);
    assert_eq!(out, [0.5; 8], "the old plan keeps running");
    let mut reports = Reports::default();
    controller.poll(&mut reports);
    assert_eq!(reports.0.len(), 1);
    assert_eq!(reports.0[0].outcome, Outcome::Refused);
    assert!(controller.is_desynchronised());
    assert_eq!(controller.status().refused, 1);
    assert_eq!(controller.in_flight(), 0, "the refused swap came back");
    assert!(matches!(
        controller.swap(&plan(2), Stamp::Default),
        Err(ControlError::Desynchronised)
    ));
}

/// With the in-flight limit lifted, a full return queue holds items on
/// the audio thread (counted, never dropped) and withholds the status
/// until they are sent; nothing is lost.
#[test]
fn a_full_return_queue_holds_items_and_loses_nothing() {
    let config = RealtimeConfig {
        commands: 1,
        ..RealtimeConfig::new(1_000, 1)
    };
    let (mut runner, mut controller) = realtime(&plan(0), &registry(), config).unwrap();
    controller.limit = 10;
    let target: PortAddress = "/half.out".parse().unwrap();
    let mut out = [0.0f32; 4];
    let mut sent = Vec::new();
    for _ in 0..3 {
        // Unrouted events: the engine takes them and counts them as
        // discards, which is all this test needs.
        let id = controller
            .send_event(target.clone(), EventPayload::Trigger, Stamp::At(Frame(0)))
            .unwrap();
        sent.push(id);
        process(&mut runner, &mut out);
    }
    assert!(runner.status().return_stalls > 0);
    assert!(!runner.held.is_empty());
    let mut reports = Reports::default();
    controller.poll(&mut reports);
    process(&mut runner, &mut out);
    controller.poll(&mut reports);
    process(&mut runner, &mut out);
    controller.poll(&mut reports);
    assert!(runner.held.is_empty());
    let ids: Vec<CommandId> = reports.0.iter().map(|r| r.id).collect();
    assert_eq!(ids, sent);
    assert_eq!(controller.in_flight(), 0);
    assert!(runner.status().status_overflows > 0);
}
