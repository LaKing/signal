//! `signal bench` (V13): what the per-frame engine costs at 96 kHz, as input to
//! D-EXEC-3 (`docs/benchmarks.md`). It drives the offline [`Engine`](signal_engine::Engine) one frame
//! at a time (and, for the block rows, *k* frames at a time), exactly as it
//! runs; the only instrumentation is a clock read around each repeat of
//! [`REPEAT_FRAMES`] frames, here and nowhere else.
//!
//! - Every registered `std.*` primitive: [`INSTANCES`] instances fed by a
//!   shared stimulus (a saw, a 2 Hz gate, a 132 bpm transport), minus the
//!   stimulus alone, per instance.
//! - The engine with an empty plan: its fixed per-frame overhead.
//! - The kick project (`projects/kick`, compiled in).
//! - Kick voices: the kick project with its `drums` instance duplicated *N*
//!   times into a tree of `std.mix`; the largest *N* whose median stays within
//!   25 % and 50 % of the 96 kHz budget.
//! - Block sizes (ADR 0019 §1): the kick and the kick voices within 25 % of
//!   the budget, run in blocks of *k* = 1, 64 and 256 frames, on one thread
//!   and on the performance cores.
//! - Scaling (ADR 0019 §2): the most kick voices within 25 % and 50 % of the
//!   budget at *k* = 128 on 1, 2, 4, 8 and all performance cores.
//! - The small-plan threshold: kick voices in segments of 16 to 256 frames on
//!   two threads (every segment on the workers) against one thread, and the
//!   smallest per-segment estimate at which two threads were faster.
//!
//! - `--only PREFIX` (M3, `experiments/m3-tanh-aliasing/`), instead of all the
//!   above: the per-instance rows of the primitives whose type name starts
//!   with PREFIX, in any namespace (a lab build's `lab.*` ones too, but never
//!   a GPU type), with `--param NAME=VALUE` setting a parameter of each.
//! - `--realtime` (ADR 0019 §4, M2.6-3), instead of all the above: kick
//!   voices in blocks of 128 frames paced at the 96 kHz period, timed block
//!   by block on 1, 8 and all performance cores (and one fewer): ordinary;
//!   with the workers in the time-constraint policy the CoreAudio driver gives
//!   them (the calling thread ordinary, so only the workers differ); and with
//!   the calling thread in it too (as a device's I/O thread is). Each row has
//!   the engine's wake-up trace (`wake`, M2.7-1): among others the time from
//!   the callback's start until the last worker joined, and the longest task
//!   body (M2.7-3: the engine's task hook is a test-only API now, so the
//!   M2.6-5 `tail` read off it is gone). `--rt-schedule` repeats the table
//!   for other worker schedules, and `--rt-policy` for other wake policies;
//!   `--rt-computation` sets the workers' time-constraint computation.
//!
//! The numbers are measurements of the machine that ran them, never pass or
//! fail; the command checks nothing.
//!
//! `--write-voices <N> <DIR>` measures nothing: it writes the kick voices as
//! a project (the soak's many-voice load, `scripts/soak.sh --voices`).
use std::process::Command;
use std::time::Duration;

use clap::Args;
use serde_json::{Value, json};
use signal_core::Registry;
use signal_engine::{Computation, RtPolicy, Schedule, performance_cores};
use signal_graph::CompositeDef;

use crate::play::{parse_computation, parse_policy};
use crate::{Failure, print_stdout};

#[cfg(feature = "lab")]
mod gpu;
mod graphs;
mod measure;
mod realtime;
#[cfg(test)]
mod tests;

#[cfg(feature = "lab")]
use gpu::gpu_partials;
use graphs::{kick_project, plan_of, primitive_graph, stimulus_graph, voices_graph, write_voices};
use measure::{ONE_THREAD, Threads, estimate_of, measure, measure_blocks, most_voices};
use realtime::realtime_table;

/// The rate every case runs at.
const SAMPLE_RATE: u32 = 96_000;

/// The seed every case runs with (the kick project's).
const SEED: u64 = 42;

/// Frames per timed repeat.
const REPEAT_FRAMES: u64 = 1024;

/// Repeats per case, at least, however short `--seconds` is.
const MIN_REPEATS: usize = 5;

/// Instances of a primitive in its graph.
const INSTANCES: usize = 16;

/// The largest voice count tried.
const MAX_VOICES: usize = 4096;

/// The block sizes the kick and kick voices are timed at (ADR 0019 §1); each
/// divides [`REPEAT_FRAMES`].
const BLOCK_SIZES: [usize; 3] = [1, 64, 256];

/// The block size of the scaling table (ADR 0019 §2).
const SCALING_BLOCK: usize = 128;

/// The kick voices and segment lengths the small-plan threshold is measured
/// at; each segment length divides [`REPEAT_FRAMES`].
const THRESHOLD_VOICES: [usize; 5] = [1, 2, 4, 8, 16];

const THRESHOLD_BLOCKS: [usize; 4] = [16, 64, 128, 256];

/// The block (and device period) of the `--realtime` table, in frames.
const RT_BLOCK: usize = 128;

/// Timed blocks per row of the `--realtime` table, at least.
const RT_MIN_BLOCKS: usize = 100;

/// How long the GPU partial bank waits for one result before it moves on.
#[cfg(feature = "lab")]
const GPU_GIVE_UP: Duration = Duration::from_secs(5);

/// How long the `--realtime` table waits for the workers to change policy.
const RT_WAIT: Duration = Duration::from_secs(1);

/// The `--realtime` variants: ordinary threads; the workers in the
/// time-constraint policy (the calling thread ordinary, as in `ordinary`:
/// only the workers differ); and the calling thread too, as a device's I/O
/// thread is.
const RT_VARIANTS: [&str; 3] = ["ordinary", "rt-workers", "rt-all"];

/// Arguments of `signal bench`.
#[derive(Args)]
pub(crate) struct BenchArgs {
    /// Time spent measuring each case, in seconds (at least 5 repeats of
    /// 1024 frames each).
    #[arg(long, default_value_t = 1.0)]
    seconds: f64,
    /// Write the kick with its `drums` composite duplicated N times into a
    /// tree of `std.mix` as a project in DIR (new or empty), and measure
    /// nothing: the soak's many-voice load.
    #[arg(long, num_args = 2, value_names = ["N", "DIR"])]
    write_voices: Option<Vec<String>>,
    /// Measure only real-time worker scheduling: kick voices in paced
    /// 128-frame blocks on 1, 8 and all performance cores (and one fewer),
    /// with ordinary and with time-constraint workers.
    #[arg(long, conflicts_with = "write_voices")]
    realtime: bool,
    /// The kick voices of the --realtime table.
    #[arg(long, default_value_t = 24, requires = "realtime")]
    rt_voices: usize,
    /// A worker schedule of the --realtime table (repeatable; default:
    /// `default`): `base` (the M2.6-4 scheduling), `default` (the real-time
    /// one `signal play` uses), or `base` changed by a comma list of
    /// `spin=<ns|period|quarter>` (idle spin) and `task=<ns>` (chain size).
    /// Under --rt-policy budget-spin the computation budget supersedes
    /// `spin=`.
    #[arg(long, requires = "realtime")]
    rt_schedule: Vec<String>,
    /// A wake policy of the --realtime table (repeatable; default: park50):
    /// park50, budget-spin, semaphore or fanout. Each runs every schedule.
    #[arg(long, requires = "realtime", value_parser = parse_policy)]
    rt_policy: Vec<RtPolicy>,
    /// The workers' time-constraint computation in the --realtime table, as
    /// a fraction of the period (more than 0, at most 1).
    #[arg(long, requires = "realtime", value_parser = parse_computation, default_value = "0.25")]
    rt_computation: Computation,
    /// Measure only the primitives whose type name starts with PREFIX (any
    /// namespace, e.g. `lab.tanh` in a lab build; never a GPU type): the
    /// per-instance rows, without the kick, voice, block and scaling rows.
    #[arg(long, value_name = "PREFIX", conflicts_with_all = ["write_voices", "realtime"])]
    only: Option<String>,
    /// With --only: set parameter NAME of every measured instance that has
    /// it to VALUE (repeatable), e.g. `--param drive=20`. A NAME that no
    /// measured type has is refused.
    #[arg(long, value_name = "NAME=VALUE", requires = "only", value_parser = parse_param)]
    param: Vec<(String, f64)>,
    /// Measure only the GPU partial bank (`lab.gpu_partials`): its cost per
    /// block on each GPU device the Setup allows (M2.7-2), next to its CPU
    /// reference.
    #[cfg(feature = "lab")]
    #[arg(long, conflicts_with_all = ["write_voices", "realtime", "only"])]
    gpu: bool,
}

/// One case's nanoseconds per frame over its repeats.
#[derive(Clone, Copy)]
struct Timing {
    median: f64,
    p99: f64,
    repeats: usize,
}

impl Timing {
    fn json(&self) -> Value {
        json!({ "median_ns": self.median, "p99_ns": self.p99, "repeats": self.repeats })
    }
}

/// The 96 kHz real-time budget per frame, in ns.
fn budget_ns() -> f64 {
    1e9 / f64::from(SAMPLE_RATE)
}

#[cfg_attr(not(feature = "lab"), allow(unused_variables))]
pub(crate) fn run(
    args: &BenchArgs,
    registry: &Registry,
    setup: Option<&std::path::Path>,
    json: bool,
) -> Result<(), Failure> {
    if let Some(voices) = &args.write_voices {
        return write_voices(voices, registry, json);
    }
    if !(args.seconds.is_finite() && args.seconds > 0.0) {
        return Err(Failure::Usage(format!(
            "--seconds must be a positive number, not {}",
            args.seconds
        )));
    }
    let seconds = args.seconds;
    let budget = budget_ns();
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    if !json {
        eprintln!("signal: bench: {seconds} s per case, {profile} build");
    }
    if args.realtime {
        let policies = if args.rt_policy.is_empty() {
            vec![RtPolicy::default()]
        } else {
            args.rt_policy.clone()
        };
        return realtime_table(
            args.rt_voices,
            &args.rt_schedule,
            (&policies, args.rt_computation),
            seconds,
            profile,
            registry,
            json,
        );
    }
    #[cfg(feature = "lab")]
    if args.gpu {
        let gpu = gpu_partials(seconds, json, setup);
        if json {
            let output = json!({
                "label": "measurement",
                "profile": profile,
                "machine": machine(),
                "sample_rate": SAMPLE_RATE,
                "seconds_per_case": seconds,
                "gpu_partials": gpu.json(),
            });
            print_stdout(&serde_json::to_string_pretty(&output).unwrap_or_default());
        } else {
            print_stdout(&format!(
                "measurement, {profile} build, {SAMPLE_RATE} Hz\n{}",
                gpu.text()
            ));
        }
        return Ok(());
    }

    let measured_type = |name: &str| match &args.only {
        Some(prefix) => name.starts_with(prefix.as_str()) && !is_gpu_type(name),
        None => name.starts_with("std."),
    };
    if let Some(prefix) = &args.only {
        let measured: Vec<_> = registry
            .iter()
            .filter(|t| measured_type(t.descriptor.type_name))
            .collect();
        if measured.is_empty() {
            return Err(Failure::Usage(format!(
                "--only {prefix}: no measurable type starts with `{prefix}`"
            )));
        }
        for (param, _) in &args.param {
            let known = measured
                .iter()
                .any(|t| t.descriptor.parameters.iter().any(|d| d.name == param));
            if !known {
                return Err(Failure::Usage(format!(
                    "--param {param}: no type measured by --only {prefix} has a parameter `{param}`"
                )));
            }
        }
    }

    let empty = measure(
        &plan_of(&CompositeDef::default(), &[], registry)?,
        registry,
        seconds,
    )?;

    let stimulus = measure(
        &plan_of(&stimulus_graph(), &[], registry)?,
        registry,
        seconds,
    )?;
    let mut primitives = Vec::new();
    for module_type in registry.iter() {
        let name = module_type.descriptor.type_name;
        if !measured_type(name) {
            continue;
        }
        let parameters: Vec<(&str, f64)> = args
            .param
            .iter()
            .filter(|(p, _)| {
                module_type
                    .descriptor
                    .parameters
                    .iter()
                    .any(|d| d.name == p)
            })
            .map(|(p, v)| (p.as_str(), *v))
            .collect();
        let graph = primitive_graph(registry, name, &parameters)?;
        let timing = measure(&plan_of(&graph, &[], registry)?, registry, seconds)?;
        let per_instance = Timing {
            median: (timing.median - stimulus.median) / INSTANCES as f64,
            p99: (timing.p99 - stimulus.median) / INSTANCES as f64,
            repeats: timing.repeats,
        };
        if !json {
            eprintln!("signal: bench: {name} {:.1} ns", per_instance.median);
        }
        primitives.push((name, per_instance, timing));
    }
    if let Some(prefix) = &args.only {
        let rows = (&empty, &stimulus, primitives.as_slice());
        only_table(prefix, &args.param, rows, (profile, seconds, budget), json);
        return Ok(());
    }

    let kick = kick_project()?;
    let kick_timing = measure(
        &plan_of(&kick.root, &kick.composites, registry)?,
        registry,
        seconds,
    )?;

    let within = [0.25, 0.5].map(|fraction| fraction * budget);
    let voices_plan = |n: usize| plan_of(&voices_graph(&kick.root, n)?, &kick.composites, registry);
    let (most, voices) = most_voices(within, |n| {
        let timing = measure(&voices_plan(n)?, registry, seconds)?;
        if !json {
            eprintln!("signal: bench: {n} voices {:.0} ns", timing.median);
        }
        Ok(timing)
    })?;

    // Block sizes (ADR 0019 §1): the kick and the kick voices within 25 % of
    // the budget (at k = 1), run k frames at a time, on one thread and on
    // the performance cores (ADR 0019 §2, the default schedule).
    let (cores, cores_source) = performance_cores();
    let all = Threads {
        threads: cores,
        schedule: Schedule::DEFAULT,
    };
    let block_voices = most[0].0.max(1);
    let kick_plan = plan_of(&kick.root, &kick.composites, registry)?;
    let block_voices_plan = voices_plan(block_voices)?;
    let mut blocks = Vec::new();
    for k in BLOCK_SIZES {
        let mut row = Vec::new();
        for on in [ONE_THREAD, all] {
            let kick = measure_blocks(&kick_plan, registry, seconds, k, on)?;
            let voices = measure_blocks(&block_voices_plan, registry, seconds, k, on)?;
            if !json {
                eprintln!(
                    "signal: bench: k = {k}, {} threads: kick {:.1} ns, {block_voices} voices {:.0} ns",
                    on.threads, kick.median, voices.median
                );
            }
            row.push((kick, voices));
        }
        blocks.push((k, row));
    }

    // Scaling (ADR 0019 §2): the most kick voices within 25 % and 50 % of
    // the budget at k = SCALING_BLOCK on 1, 2, 4, 8 and all performance
    // cores, with the default schedule.
    let mut thread_counts = vec![1, 2, 4, 8, cores];
    thread_counts.sort_unstable();
    thread_counts.dedup();
    let mut scaling = Vec::new();
    for threads in thread_counts {
        let on = Threads {
            threads,
            schedule: Schedule::DEFAULT,
        };
        let (most, measured) = most_voices(within, |n| {
            let timing = measure_blocks(&voices_plan(n)?, registry, seconds, SCALING_BLOCK, on)?;
            if !json {
                eprintln!(
                    "signal: bench: k = {SCALING_BLOCK}, {threads} threads: {n} voices {:.0} ns",
                    timing.median
                );
            }
            Ok(timing)
        })?;
        scaling.push((threads, most, measured));
    }

    // The small-plan threshold (ADR 0019 §2): kick voices in segments of k
    // frames, on 2 threads with every segment on the workers against one
    // thread; the plan's estimate per segment where the workers start to win.
    let forced = Threads {
        threads: 2,
        schedule: Schedule::FORCED,
    };
    let mut threshold = Vec::new();
    for n in THRESHOLD_VOICES {
        let plan = voices_plan(n)?;
        let estimate = estimate_of(&plan, registry)?;
        for k in THRESHOLD_BLOCKS {
            let one = measure_blocks(&plan, registry, seconds, k, ONE_THREAD)?;
            let two = measure_blocks(&plan, registry, seconds, k, forced)?;
            if !json {
                eprintln!(
                    "signal: bench: threshold: {n} voices, k = {k}: estimate {} ns, 1 thread {:.0} ns, 2 threads {:.0} ns",
                    estimate.0 * k as u64,
                    one.median,
                    two.median
                );
            }
            threshold.push((n, k, estimate, one, two));
        }
    }
    let crossover = threshold
        .iter()
        .filter(|(_, _, _, one, two)| two.median < one.median)
        .map(|(_, k, estimate, _, _)| estimate.0 * *k as u64)
        .min();

    // The GPU partial bank (ADR 0019 §3), in a `--features lab` build.
    #[cfg(feature = "lab")]
    let gpu = gpu_partials(seconds, json, setup);

    let voices_json = |(n, timing): &(usize, Option<Timing>), limit: f64| {
        json!({
            "limit_ns": limit,
            "voices": n,
            "timing": timing.as_ref().map(Timing::json),
            "budget_fraction": timing.map(|t| t.median / budget),
        })
    };
    if json {
        let output = json!({
            "label": "measurement",
            "profile": profile,
            "machine": machine(),
            "sample_rate": SAMPLE_RATE,
            "budget_ns": budget,
            "seconds_per_case": seconds,
            "frames_per_repeat": REPEAT_FRAMES,
            "engine_empty": empty.json(),
            "stimulus": stimulus.json(),
            "primitives": primitives.iter().map(|(name, per_instance, graph)| json!({
                "type": name,
                "instances": INSTANCES,
                "median_ns": per_instance.median,
                "p99_ns": per_instance.p99,
                "repeats": per_instance.repeats,
                "graph": graph.json(),
            })).collect::<Vec<_>>(),
            "kick": {
                "median_ns": kick_timing.median,
                "p99_ns": kick_timing.p99,
                "repeats": kick_timing.repeats,
                "budget_fraction": kick_timing.median / budget,
            },
            "kick_voices": {
                "criterion": "median",
                "within_25_percent": voices_json(&most[0], within[0]),
                "within_50_percent": voices_json(&most[1], within[1]),
                "measured": voices.iter().map(|(n, t)| json!({
                    "voices": n, "median_ns": t.median, "p99_ns": t.p99, "repeats": t.repeats,
                })).collect::<Vec<_>>(),
            },
            "blocks": {
                "voices": block_voices,
                "threads": cores,
                "measured": blocks.iter().map(|(k, row)| json!({
                    "k": k,
                    "kick": row[0].0.json(),
                    "kick_voices": row[0].1.json(),
                    "on_performance_cores": {
                        "threads": cores,
                        "kick": row[1].0.json(),
                        "kick_voices": row[1].1.json(),
                    },
                })).collect::<Vec<_>>(),
            },
            "scaling": {
                "block": SCALING_BLOCK,
                "performance_cores": cores,
                "cores_source": cores_source.name(),
                "rows": scaling.iter().map(|(threads, most, measured)| json!({
                    "threads": threads,
                    "within_25_percent": voices_json(&most[0], within[0]),
                    "within_50_percent": voices_json(&most[1], within[1]),
                    "measured": measured.iter().map(|(n, t)| json!({
                        "voices": n, "median_ns": t.median, "p99_ns": t.p99, "repeats": t.repeats,
                    })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            },
            "parallel_threshold": {
                "threads": forced.threads,
                "crossover_ns": crossover,
                "rows": threshold.iter().map(|(n, k, (estimate, units, tasks), one, two)| json!({
                    "voices": n,
                    "k": k,
                    "units": units,
                    "tasks": tasks,
                    "estimate_ns": estimate * *k as u64,
                    "one_thread": one.json(),
                    "two_threads": two.json(),
                })).collect::<Vec<_>>(),
            },
        });
        #[cfg(feature = "lab")]
        let output = {
            let mut output = output;
            output["gpu_partials"] = gpu.json();
            output
        };
        print_stdout(&serde_json::to_string_pretty(&output).unwrap_or_default());
    } else {
        let mut text = format!(
            "measurement, {profile} build, {SAMPLE_RATE} Hz (budget {budget:.0} ns per frame)\n\
             engine, empty plan        {:>9.1} ns/frame (p99 {:.1})\n\
             stimulus alone            {:>9.1} ns/frame (p99 {:.1})\n\
             per instance (median, p99 ns/frame; {INSTANCES} instances minus the stimulus):\n",
            empty.median, empty.p99, stimulus.median, stimulus.p99
        );
        for (name, timing, _) in &primitives {
            text.push_str(&format!(
                "  {name:<22}  {:>8.1}  {:>8.1}\n",
                timing.median, timing.p99
            ));
        }
        text.push_str(&format!(
            "kick project              {:>9.1} ns/frame (p99 {:.1}), {:.1} % of the budget\n\
             kick voices within 25 %   {:>9}\n\
             kick voices within 50 %   {:>9}",
            kick_timing.median,
            kick_timing.p99,
            100.0 * kick_timing.median / budget,
            most[0].0,
            most[1].0
        ));
        text.push_str(&format!(
            "\nblocks of k frames (median, p99 ns/frame; kick, then {block_voices} kick voices; \
             1 thread, then {cores}):"
        ));
        for (k, row) in &blocks {
            for (on, (kick, voices)) in [1, cores].iter().zip(row) {
                text.push_str(&format!(
                    "\n  k = {k:<4} {on:>2} threads  {:>9.1}  {:>9.1}  {:>9.1}  {:>9.1}",
                    kick.median, kick.p99, voices.median, voices.p99
                ));
            }
        }
        text.push_str(&format!(
            "\nscaling at k = {SCALING_BLOCK} (kick voices within 25 %, 50 %; {cores} performance \
             cores, {}):",
            cores_source.name()
        ));
        for (threads, most, _) in &scaling {
            text.push_str(&format!(
                "\n  {threads:>2} threads  {:>6}  {:>6}",
                most[0].0, most[1].0
            ));
        }
        text.push_str(&format!(
            "\nparallel threshold (2 threads, every segment on the workers): crossover {}",
            crossover.map_or("none measured".to_owned(), |ns| format!(
                "{ns} ns per segment"
            ))
        ));
        #[cfg(feature = "lab")]
        text.push_str(&format!("\n{}", gpu.text()));
        print_stdout(&text);
    }
    Ok(())
}

/// A measured primitive: its name, its per-instance timing and its graph's.
type PrimitiveRow<'a> = (&'a str, Timing, Timing);

/// Prints the `--only` table: the empty plan, the stimulus and the
/// per-instance rows, as the full table has them.
fn only_table(
    prefix: &str,
    parameters: &[(String, f64)],
    (empty, stimulus, primitives): (&Timing, &Timing, &[PrimitiveRow<'_>]),
    (profile, seconds, budget): (&str, f64, f64),
    json: bool,
) {
    if json {
        let output = json!({
            "label": "measurement",
            "profile": profile,
            "machine": machine(),
            "sample_rate": SAMPLE_RATE,
            "budget_ns": budget,
            "seconds_per_case": seconds,
            "frames_per_repeat": REPEAT_FRAMES,
            "only": prefix,
            "parameters": parameters.iter().map(|(p, v)| (p.clone(), json!(v))).collect::<serde_json::Map<_, _>>(),
            "engine_empty": empty.json(),
            "stimulus": stimulus.json(),
            "primitives": primitives.iter().map(|(name, per_instance, graph)| json!({
                "type": name,
                "instances": INSTANCES,
                "median_ns": per_instance.median,
                "p99_ns": per_instance.p99,
                "repeats": per_instance.repeats,
                "graph": graph.json(),
            })).collect::<Vec<_>>(),
        });
        print_stdout(&serde_json::to_string_pretty(&output).unwrap_or_default());
        return;
    }
    let set: Vec<String> = parameters
        .iter()
        .map(|(p, v)| format!("{p} = {v}"))
        .collect();
    let mut text = format!(
        "measurement, {profile} build, {SAMPLE_RATE} Hz (budget {budget:.0} ns per frame)\n\
         engine, empty plan        {:>9.1} ns/frame (p99 {:.1})\n\
         stimulus alone            {:>9.1} ns/frame (p99 {:.1})\n\
         per instance (median, p99 ns/frame; {INSTANCES} instances minus the stimulus; \
         types starting with `{prefix}`{}):",
        empty.median,
        empty.p99,
        stimulus.median,
        stimulus.p99,
        if set.is_empty() {
            String::new()
        } else {
            format!(", {}", set.join(", "))
        }
    );
    for (name, timing, _) in primitives {
        text.push_str(&format!(
            "\n  {name:<22}  {:>8.1}  {:>8.1}",
            timing.median, timing.p99
        ));
    }
    print_stdout(&text);
}

/// `NAME=VALUE` of `--param`.
fn parse_param(text: &str) -> Result<(String, f64), String> {
    let (name, value) = text
        .split_once('=')
        .ok_or_else(|| format!("expected NAME=VALUE, not `{text}`"))?;
    let value: f64 = value
        .trim()
        .parse()
        .map_err(|_| format!("`{value}` is not a number"))?;
    if !value.is_finite() {
        return Err(format!("`{value}` is not finite"));
    }
    Ok((name.trim().to_owned(), value))
}

/// Whether `name` runs on a GPU device (never measured by `--only`).
fn is_gpu_type(name: &str) -> bool {
    #[cfg(feature = "lab")]
    {
        signal_lab::GPU_TYPES.contains(&name)
    }
    #[cfg(not(feature = "lab"))]
    {
        let _ = name;
        false
    }
}

/// The machine, from `sysctl` (null where it does not answer).
fn machine() -> Value {
    let sysctl = |key: &str| {
        Command::new("sysctl")
            .args(["-n", key])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    json!({
        "model": sysctl("hw.model"),
        "cpu": sysctl("machdep.cpu.brand_string"),
        "cores": sysctl("hw.ncpu"),
        "performance_cores": sysctl("hw.perflevel0.physicalcpu"),
        "memory_bytes": sysctl("hw.memsize"),
        "os": sysctl("kern.osproductversion"),
    })
}
