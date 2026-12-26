//! Builders of plans, engines and events.

// Each test binary uses part of this module.
#![allow(dead_code, unused_imports)]

use signal_core::{
    Curve, EventPayload, Feedthrough, Frame, InstanceAddress, PortAddress, SplitMix64,
};
use signal_engine::{Engine, EngineConfig, ExternalEvent, Schedule};
use signal_graph::{CompositeDef, ConnectionDef, ExecutionPlan, Exports, InstanceDef, build_plan};

use super::latent::latent_registry;
use super::{descriptor, port, push, registry};

pub fn addr(text: &str) -> InstanceAddress {
    text.parse().unwrap()
}

pub fn port_addr(text: &str) -> PortAddress {
    text.parse().unwrap()
}

pub fn inst(name: &str, module: &str) -> InstanceDef {
    InstanceDef {
        name: name.to_owned(),
        module: module.to_owned(),
        parameters: Default::default(),
        scope: None,
    }
}

pub fn inst_with(name: &str, module: &str, parameters: &[(&str, f64)]) -> InstanceDef {
    InstanceDef {
        parameters: parameters
            .iter()
            .map(|(name, value)| ((*name).to_owned(), *value))
            .collect(),
        ..inst(name, module)
    }
}

pub fn conn(from: &str, to: &str) -> ConnectionDef {
    ConnectionDef {
        from: from.to_owned(),
        to: to.to_owned(),
        scale: None,
    }
}

pub fn scaled(from: &str, to: &str, scale: f64) -> ConnectionDef {
    ConnectionDef {
        scale: Some(scale),
        ..conn(from, to)
    }
}

/// The plan of a project (a root composite) of fixture instances.
pub fn plan(instances: Vec<InstanceDef>, connections: Vec<ConnectionDef>) -> ExecutionPlan {
    let root = CompositeDef {
        seed: None,
        name: "project".to_owned(),
        instances,
        connections,
        exports: Exports::default(),
        sleep: Vec::new(),
    };
    build_plan(&root, &[], &latent_registry(), 1).unwrap()
}

/// An engine for `plan` at `sample_rate` and seed 42.
pub fn engine(plan: &ExecutionPlan, sample_rate: u32, external: Vec<ExternalEvent>) -> Engine {
    engine_seeded(plan, sample_rate, 42, external)
}

pub fn engine_seeded(
    plan: &ExecutionPlan,
    sample_rate: u32,
    seed: u64,
    external: Vec<ExternalEvent>,
) -> Engine {
    let config = EngineConfig::new(sample_rate, seed);
    Engine::new(plan, &registry(), config, external).unwrap()
}

/// The configuration of an engine on `threads` threads (ADR 0019 §2); with
/// more than one, every segment of a plan with two tasks or more runs on the
/// workers, one task per unit (`Schedule::FORCED`).
pub fn config_threads(sample_rate: u32, seed: u64, threads: usize) -> EngineConfig {
    EngineConfig {
        threads,
        schedule: if threads > 1 {
            Schedule::FORCED
        } else {
            Schedule::DEFAULT
        },
        ..EngineConfig::new(sample_rate, seed)
    }
}

/// [`engine`] on `threads` threads ([`config_threads`]).
pub fn engine_threads(
    plan: &ExecutionPlan,
    sample_rate: u32,
    threads: usize,
    external: Vec<ExternalEvent>,
) -> Engine {
    let config = config_threads(sample_rate, 42, threads);
    Engine::new(plan, &registry(), config, external).unwrap()
}

pub fn ext(frame: u64, sequence: u64, target: &str, payload: EventPayload) -> ExternalEvent {
    ExternalEvent {
        frame: Frame(frame),
        sequence,
        target: port_addr(target),
        payload,
    }
}

pub fn ramp(to: f64, frames: u64) -> EventPayload {
    EventPayload::Ramp {
        to,
        frames,
        curve: Curve::Linear,
    }
}

/// Runs `frames` frames and returns `read` after each.
pub fn trace(engine: &mut Engine, frames: usize, read: impl Fn(&Engine) -> f64) -> Vec<f64> {
    (0..frames)
        .map(|_| {
            engine.run_frame();
            read(engine)
        })
        .collect()
}

/// The output of signal port `port` after each of `frames` frames.
pub fn output_trace(engine: &mut Engine, frames: usize, port: &str) -> Vec<f64> {
    let port = port_addr(port);
    trace(engine, frames, |e| e.signal_output(&port).unwrap())
}

/// The base of parameter `port` after each of `frames` frames.
pub fn base_trace(engine: &mut Engine, frames: usize, port: &str) -> Vec<f64> {
    let port = port_addr(port);
    trace(engine, frames, |e| e.parameter(&port).unwrap().base)
}

/// A topological order of `plan`'s per-frame dependency graph with ties broken
/// by a seeded random choice instead of by address (ADR 0016 §1).
pub fn random_order(plan: &ExecutionPlan, seed: u64) -> Vec<InstanceAddress> {
    let state_output = |a: &InstanceAddress| {
        plan.instances
            .iter()
            .any(|i| &i.address == a && i.descriptor.feedthrough == Feedthrough::StateOutput)
    };
    let mut edges = Vec::new();
    for (target, sources) in &plan.sources {
        for source in sources {
            let from = source.from.instance();
            if !state_output(&from) {
                edges.push((from, target.instance()));
            }
        }
    }
    let mut remaining: Vec<InstanceAddress> =
        plan.instances.iter().map(|i| i.address.clone()).collect();
    let mut rng = SplitMix64::new(seed);
    let mut order = Vec::new();
    while !remaining.is_empty() {
        let ready: Vec<usize> = (0..remaining.len())
            .filter(|&k| {
                !edges
                    .iter()
                    .any(|(from, to)| to == &remaining[k] && remaining.contains(from))
            })
            .collect();
        let pick = ready[(rng.next_u64() % ready.len() as u64) as usize];
        order.push(remaining.remove(pick));
    }
    order
}
