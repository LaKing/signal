//! A render timed.

use std::collections::BTreeMap;
use std::time::Instant;

use signal_core::Registry;
use signal_engine::{Engine, EngineConfig, Schedule};
use signal_graph::ExecutionPlan;

use super::{MAX_VOICES, MIN_REPEATS, REPEAT_FRAMES, SAMPLE_RATE, SEED, Timing};
use crate::Failure;

/// Voice counts with their timings, in order.
pub(super) type Measured = BTreeMap<usize, Timing>;

/// The most voices whose median stays within each limit of `within`, by
/// doubling until over the larger limit and then bisecting below each limit,
/// with every count measured (by `timing`, once each).
#[allow(clippy::type_complexity)]
pub(super) fn most_voices(
    within: [f64; 2],
    mut timing: impl FnMut(usize) -> Result<Timing, Failure>,
) -> Result<(Vec<(usize, Option<Timing>)>, Measured), Failure> {
    let mut measured = Measured::new();
    let mut voice_timing = |n: usize| -> Result<Timing, Failure> {
        if let Some(timing) = measured.get(&n) {
            return Ok(*timing);
        }
        let result = timing(n)?;
        measured.insert(n, result);
        Ok(result)
    };
    let mut over = 1;
    while over < MAX_VOICES && voice_timing(over)?.median <= within[1] {
        over *= 2;
    }
    let mut most = Vec::new();
    for limit in within {
        let (mut fits, mut fails) = (0, over);
        while fails - fits > 1 {
            let mid = (fits + fails) / 2;
            if voice_timing(mid)?.median <= limit {
                fits = mid;
            } else {
                fails = mid;
            }
        }
        if fits == MAX_VOICES - 1 && voice_timing(MAX_VOICES)?.median <= limit {
            fits = MAX_VOICES;
        }
        most.push((
            fits,
            if fits > 0 {
                Some(voice_timing(fits)?)
            } else {
                None
            },
        ));
    }
    Ok((most, measured))
}

/// A plan's estimated cost per frame in ns (the engine's, from the static
/// costs), its units and its tasks with one task per unit.
pub(super) fn estimate_of(
    plan: &ExecutionPlan,
    registry: &Registry,
) -> Result<(u64, usize, usize), Failure> {
    let config = EngineConfig {
        threads: 1,
        schedule: Schedule::FORCED,
        ..EngineConfig::new(SAMPLE_RATE, SEED)
    };
    let engine = Engine::new(plan, registry, config, Vec::new())
        .map_err(|e| Failure::Internal(e.to_string()))?;
    let stats = engine.schedule_stats();
    Ok((stats.estimate_ns, stats.units, stats.tasks))
}

/// Times `plan` for about `seconds` one frame at a time: see [`measure_blocks`].
pub(super) fn measure(
    plan: &ExecutionPlan,
    registry: &Registry,
    seconds: f64,
) -> Result<Timing, Failure> {
    measure_blocks(plan, registry, seconds, 1, ONE_THREAD)
}

/// How a case runs: its threads, the calling thread included, and when a
/// segment runs on the workers.
#[derive(Clone, Copy)]
pub(super) struct Threads {
    pub(super) threads: usize,
    pub(super) schedule: Schedule,
}

pub(super) const ONE_THREAD: Threads = Threads {
    threads: 1,
    schedule: Schedule::DEFAULT,
};

/// Times `plan` for about `seconds` in blocks of `k` frames (a divisor of
/// [`REPEAT_FRAMES`]) on `on.threads` threads: repeats of [`REPEAT_FRAMES`]
/// frames after one untimed repeat.
pub(super) fn measure_blocks(
    plan: &ExecutionPlan,
    registry: &Registry,
    seconds: f64,
    k: usize,
    on: Threads,
) -> Result<Timing, Failure> {
    let config = EngineConfig {
        block_capacity: k,
        threads: on.threads,
        schedule: on.schedule,
        ..EngineConfig::new(SAMPLE_RATE, SEED)
    };
    let mut engine = Engine::new(plan, registry, config, Vec::new())
        .map_err(|e| Failure::Internal(e.to_string()))?;
    let blocks = REPEAT_FRAMES / k as u64;
    for _ in 0..blocks {
        engine.run_block(k);
    }
    let mut repeats = Vec::new();
    let start = Instant::now();
    while repeats.len() < MIN_REPEATS || start.elapsed().as_secs_f64() < seconds {
        let began = Instant::now();
        for _ in 0..blocks {
            engine.run_block(k);
        }
        repeats.push(began.elapsed().as_nanos() as f64 / REPEAT_FRAMES as f64);
    }
    Ok(timing_of(repeats))
}

/// The median and p99 (nearest rank) of `repeats`.
pub(super) fn timing_of(mut repeats: Vec<f64>) -> Timing {
    repeats.sort_by(f64::total_cmp);
    let rank = |p: f64| {
        let k = ((p * repeats.len() as f64).ceil() as usize).clamp(1, repeats.len());
        repeats.get(k - 1).copied().unwrap_or_default()
    };
    Timing {
        median: rank(0.5),
        p99: rank(0.99),
        repeats: repeats.len(),
    }
}
