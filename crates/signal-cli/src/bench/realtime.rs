//! The real-time table: wake times and misses by schedule.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;
use signal_audio::{TimeConstraint, WorkerPath, rt_thread};
use signal_core::Registry;
use signal_engine::{
    Computation, Engine, EngineConfig, RtPolicy, Schedule, WakeStats, Workers, performance_cores,
};

use super::graphs::{kick_project, plan_of, voices_graph};
use super::{
    MAX_VOICES, REPEAT_FRAMES, RT_BLOCK, RT_MIN_BLOCKS, RT_VARIANTS, RT_WAIT, SAMPLE_RATE, SEED,
    machine,
};
use crate::{Failure, print_stdout};

/// One row of the `--realtime` table, in ns per block.
pub(super) struct RtRow {
    pub(super) threads: usize,
    workers: usize,
    pub(super) schedule: String,
    policy: RtPolicy,
    /// What idle workers blocked on (`ScheduleStats::waiter`).
    waiter: &'static str,
    /// The engine's wake-up trace (M2.7-1).
    wake: Option<WakeStats>,
    variant: &'static str,
    paths: Vec<WorkerPath>,
    caller: Option<WorkerPath>,
    pub(super) block: Spread,
    over_quarter: usize,
    over_period: usize,
}

/// The median, p99 (nearest rank) and maximum of some figures.
#[derive(Clone, Copy, Default)]
pub(super) struct Spread {
    pub(super) median: f64,
    pub(super) p99: f64,
    pub(super) max: f64,
}

impl Spread {
    fn of(mut values: Vec<f64>) -> Spread {
        values.sort_by(f64::total_cmp);
        let rank = |p: f64| {
            let k = ((p * values.len() as f64).ceil() as usize).clamp(1, values.len().max(1));
            values.get(k - 1).copied().unwrap_or_default()
        };
        Spread {
            median: rank(0.5),
            p99: rank(0.99),
            max: values.last().copied().unwrap_or_default(),
        }
    }
}

/// A trace figure in µs for the progress line, or "—" where there is none
/// (`needs`: the workers a figure needs; a last join needs one).
fn wake_us(ns: Option<u64>, needs: usize) -> String {
    match ns {
        Some(ns) if needs > 0 => format!("{:.1} µs", ns as f64 / 1e3),
        _ => "—".to_owned(),
    }
}

/// The worker scheduling of the M2.6-4 checkpoint (dafa32b), pinned so that
/// `base` rows stay comparable whatever the defaults become.
const BASE_SCHEDULE: Schedule = Schedule {
    task_min_ns: 2_000,
    parallel_min_ns: 50_000,
    min_frames: 16,
    spin_ns: 50_000,
    plan_budget: false,
    ..Schedule::DEFAULT
};

/// The schedule named by an `--rt-schedule` value (see [`BenchArgs`](crate::bench::BenchArgs)) for
/// `threads` threads.
pub(super) fn rt_schedule(spec: &str, period_ns: u64, threads: usize) -> Result<Schedule, Failure> {
    match spec {
        "base" => return Ok(BASE_SCHEDULE),
        "default" => return Ok(Schedule::realtime(period_ns, threads)),
        _ => {}
    }
    let usage = || {
        Failure::Usage(format!(
            "--rt-schedule: `{spec}` is not base, default or a comma list of \
             spin=<ns|period|quarter> and task=<ns>"
        ))
    };
    let mut schedule = BASE_SCHEDULE;
    for part in spec.split(',') {
        let (key, value) = part.split_once('=').ok_or_else(usage)?;
        let number = |v: &str| v.parse::<u64>().map_err(|_| usage());
        match (key, value) {
            ("spin", "period") => schedule.spin_ns = period_ns,
            ("spin", "quarter") => schedule.spin_ns = period_ns / 4,
            ("spin", v) => schedule.spin_ns = number(v)?,
            ("task", v) => schedule.task_min_ns = number(v)?,
            _ => return Err(usage()),
        }
    }
    Ok(schedule)
}

/// Puts every worker into `policy` (offline, without a workgroup) and says
/// which path each took.
fn enter_workers(workers: &Workers, policy: TimeConstraint) -> Vec<WorkerPath> {
    let paths = Arc::new(Mutex::new(vec![None; workers.count()]));
    let slots = Arc::clone(&paths);
    let generation = workers.post(move |w| {
        let path = rt_thread::enter(&policy, Err("offline: no device workgroup"));
        let mut slots = slots.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = slots.get_mut(w) {
            *slot = Some(path);
        }
    });
    let _ = workers.wait(generation, RT_WAIT);
    let paths = paths.lock().unwrap_or_else(PoisonError::into_inner);
    paths
        .iter()
        .map(|p| {
            p.clone()
                .unwrap_or_else(|| WorkerPath::None("pending".to_owned()))
        })
        .collect()
}

/// `--realtime`: `voices` kick voices in blocks of [`RT_BLOCK`] frames, one
/// block per period of 128 frames at 96 kHz (the thread sleeps between
/// blocks, so idle workers park as they do with a device), each block timed,
/// on 1, 8, the real-time auto count (two thirds of the performance cores)
/// and all of them, in each of
/// [`RT_VARIANTS`]: ordinary; the workers in the time-constraint policy the
/// CoreAudio driver sets (`TimeConstraint::from_period`), the calling thread
/// ordinary; and the calling thread in it too; once per schedule of
/// `schedules` (`default` when empty).
pub(super) fn realtime_table(
    voices: usize,
    schedules: &[String],
    (policies, computation): (&[RtPolicy], Computation),
    seconds: f64,
    profile: &str,
    registry: &Registry,
    json: bool,
) -> Result<(), Failure> {
    if !(1..=MAX_VOICES).contains(&voices) {
        return Err(Failure::Usage(format!(
            "--rt-voices must be from 1 to {MAX_VOICES}, not {voices}"
        )));
    }
    let kick = kick_project()?;
    let plan = plan_of(
        &voices_graph(&kick.root, voices)?,
        &kick.composites,
        registry,
    )?;
    let (cores, cores_source) = performance_cores();
    let mut thread_counts = vec![1, 8, signal_engine::realtime_threads(), cores];
    thread_counts.sort_unstable();
    thread_counts.dedup();
    let period = Duration::from_secs_f64(RT_BLOCK as f64 / f64::from(SAMPLE_RATE));
    let period_ns = period.as_nanos() as f64;
    let blocks = ((seconds / period.as_secs_f64()).ceil() as usize).max(RT_MIN_BLOCKS);
    let timebase = rt_thread::timebase();
    let policy = TimeConstraint::for_period(RT_BLOCK as u32, SAMPLE_RATE, timebase, computation);
    let default = ["default".to_owned()];
    let schedules = if schedules.is_empty() {
        &default[..]
    } else {
        schedules
    };
    let period_ns_whole = period.as_nanos() as u64;
    for spec in schedules {
        rt_schedule(spec, period_ns_whole, 1)?;
    }

    let mut rows = Vec::new();
    for &threads in &thread_counts {
        for name in schedules {
            for &rt_policy in policies {
                let schedule = Schedule {
                    policy: rt_policy,
                    budget_ns: computation.of_ns(period_ns_whole),
                    trace: true,
                    ..rt_schedule(name, period_ns_whole, threads)?
                };
                for variant in RT_VARIANTS {
                    // In real time, as `signal play` runs: the worker
                    // budget then takes the block's period (M2.10-6).
                    let config = EngineConfig {
                        block_capacity: RT_BLOCK,
                        threads,
                        schedule,
                        realtime: true,
                        ..EngineConfig::new(SAMPLE_RATE, SEED)
                    };
                    let mut engine = Engine::with_waiter(
                        &plan,
                        registry,
                        config,
                        Vec::new(),
                        Some(rt_thread::mach_semaphores),
                    )
                    .map_err(|e| Failure::Internal(e.to_string()))?;
                    let workers = engine.workers();
                    let paths = if variant == "ordinary" {
                        Vec::new()
                    } else {
                        enter_workers(&workers, policy)
                    };
                    let caller = (variant == "rt-all")
                        .then(|| rt_thread::enter(&policy, Err("offline: no device workgroup")));
                    // Untimed: one repeat's worth of blocks.
                    for _ in 0..REPEAT_FRAMES as usize / RT_BLOCK {
                        engine.begin_callback(RT_BLOCK);
                        engine.run_block(RT_BLOCK);
                        engine.end_callback();
                    }
                    let mut times = Vec::with_capacity(blocks);
                    let mut next = Instant::now() + period;
                    for _ in 0..blocks {
                        if let Some(wait) = next.checked_duration_since(Instant::now()) {
                            thread::sleep(wait);
                        }
                        let began = Instant::now();
                        // As a callback: the wake policy's start and end too.
                        engine.begin_callback(RT_BLOCK);
                        engine.run_block(RT_BLOCK);
                        engine.end_callback();
                        times.push(began.elapsed().as_nanos() as f64);
                        next = (next + period).max(Instant::now());
                    }
                    if variant != "ordinary" {
                        let generation = workers.post(|_| rt_thread::exit());
                        let _ = workers.wait(generation, RT_WAIT);
                    }
                    if caller.is_some() {
                        rt_thread::exit();
                    }
                    let waiter = engine.schedule_stats().waiter;
                    let wake = engine.wake_stats();
                    drop(engine);
                    let row = RtRow {
                        threads,
                        workers: workers.count(),
                        schedule: name.clone(),
                        policy: rt_policy,
                        waiter,
                        wake,
                        variant,
                        paths,
                        caller,
                        over_quarter: times.iter().filter(|&&t| t > 0.25 * period_ns).count(),
                        over_period: times.iter().filter(|&&t| t > period_ns).count(),
                        block: Spread::of(times),
                    };
                    if !json {
                        eprintln!(
                            "signal: bench: realtime: {threads} threads, {name}, {rt_policy}, {variant}: median {:.1} µs, \
                     p99 {:.1} µs; last join p99 {}, slowest task p99 {}",
                            row.block.median / 1e3,
                            row.block.p99 / 1e3,
                            wake_us(row.wake.as_ref().map(|w| w.last_join.p99_ns), row.workers),
                            wake_us(row.wake.as_ref().map(|w| w.slowest_task.p99_ns), 1)
                        );
                    }
                    rows.push(row);
                }
            }
        }
    }

    let paths = |paths: &[WorkerPath]| -> String {
        let mut names: Vec<String> = paths.iter().map(ToString::to_string).collect();
        names.dedup();
        if names.is_empty() {
            "ordinary".to_owned()
        } else {
            names.join(", ")
        }
    };
    if json {
        let output = json!({
            "label": "measurement",
            "table": "realtime_workers",
            "profile": profile,
            "machine": machine(),
            "sample_rate": SAMPLE_RATE,
            "block_frames": RT_BLOCK,
            "period_ns": period_ns,
            "voices": voices,
            "blocks_per_row": blocks,
            "performance_cores": cores,
            "cores_source": cores_source.name(),
            "policy": {
                "timebase": [timebase.0, timebase.1],
                "period_ticks": policy.period,
                "computation_ticks": policy.computation,
                "constraint_ticks": policy.constraint,
                "computation_fraction": computation.fraction(),
            },
            "rows": rows.iter().map(|r| json!({
                "threads": r.threads,
                "workers": r.workers,
                "schedule": r.schedule,
                "rt_policy": r.policy.name(),
                "waiter": r.waiter,
                "wake": r.wake.as_ref().map(crate::play::wake_json),
                "variant": r.variant,
                "caller": r.caller.as_ref().map_or("ordinary".to_owned(), ToString::to_string),
                "paths": r.paths.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "median_ns": r.block.median,
                "p99_ns": r.block.p99,
                "max_ns": r.block.max,
                "median_fraction": r.block.median / period_ns,
                "p99_fraction": r.block.p99 / period_ns,
                "over_25_percent": r.over_quarter,
                "over_period": r.over_period,
            })).collect::<Vec<_>>(),
        });
        print_stdout(&serde_json::to_string_pretty(&output).unwrap_or_default());
    } else {
        let mut text = format!(
            "real-time workers: {voices} kick voices, blocks of {RT_BLOCK} frames paced at {:.1} µs, \
             {blocks} blocks per row, {cores} performance cores ({})\n\
             µs per block; last worker join (from the callback's start) and slowest task, from the \
             engine's wake-up trace: median / p99 / max\n\
             threads  schedule  policy       variant       median     p99     max  >25 %  >100 %  \
             last join              slowest task           workers",
            period_ns / 1e3,
            cores_source.name()
        );
        // The trace's spreads; "—" where there is none (no worker joins on
        // one thread, so no last join there).
        let spread = |s: Option<signal_engine::Spread>| match s {
            Some(s) if s.count > 0 => format!(
                "{:.1} / {:.1} / {:.1}",
                s.median_ns as f64 / 1e3,
                s.p99_ns as f64 / 1e3,
                s.max_ns as f64 / 1e3
            ),
            _ => "—".to_owned(),
        };
        for r in &rows {
            text.push_str(&format!(
                "\n  {:>5}  {:<8}  {:<11}  {:<11} {:>7.1} {:>7.1} {:>7.1} {:>6} {:>7}  {:<22} {:<22} {}",
                r.threads,
                r.schedule,
                r.policy.name(),
                r.variant,
                r.block.median / 1e3,
                r.block.p99 / 1e3,
                r.block.max / 1e3,
                r.over_quarter,
                r.over_period,
                spread(r.wake.as_ref().map(|w| w.last_join)),
                spread(r.wake.as_ref().map(|w| w.slowest_task)),
                paths(&r.paths)
            ));
        }
        print_stdout(&text);
    }
    Ok(())
}
