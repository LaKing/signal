//! Block execution (M2.6-1, ADR 0019 §1): the determinism matrix (AC1), the
//! cycle units (AC3) and `signal render --block` (C5). Audio and log are
//! bit-identical for every block size and a seeded random partition, and
//! identical to the per-frame engine: the kick, pulse and session hashes
//! below were recorded with the per-frame engine at 72886ec, before block
//! execution existed.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use signal_core::{EventPayload, Frame, Registry, SplitMix64};
use signal_engine::{Engine, EngineConfig, EngineError, ExternalEvent, HookPoint, Schedule};
use signal_graph::{CompositeDef, ConnectionDef, ExecutionPlan, InstanceDef, build_plan};
use signal_output::{
    Render, VectorTap, VectorTrack, render_blocks, render_blocks_tapped, render_with,
};
use signal_project::{Project, SourceFile};

#[path = "blocks/graphs.rs"]
mod graphs;
#[path = "blocks/sessions.rs"]
mod sessions;

/// The block sizes of the matrix (AC1).
const SIZES: [usize; 7] = [1, 2, 3, 7, 64, 128, 256];

/// M2.6-2's thread counts and block sizes (ADR 0019 §2).
const THREADS: [usize; 5] = [1, 2, 3, 4, 8];

const THREAD_SIZES: [usize; 3] = [1, 64, 256];

/// Frames of the kick and pulse rows (about 2 s at 96 kHz).
const PROJECT_FRAMES: u64 = 200_000;

/// (audio FNV, log FNV) of the per-frame engine at 72886ec, recorded with
/// `signal --json render projects/<p> --frames 200000` built from the
/// unmodified worktree, before any edit of M2.6-1. The kick's log since its
/// beats and ghost notes meet in a `std.merge` (ADR 0054, 2026-11-05): the
/// merge's own deliveries are logged too; the audio is unchanged.
const KICK_PER_FRAME: (&str, &str) = ("bb216fac2da73b75", "8e9f1dc5e7a6ea47");

const PULSE_PER_FRAME: (&str, &str) = ("d449c12fda759cbd", "a0635e895edc5db3");

/// The same for the scripted session, recorded with [`session_script`] driven
/// by `render_with` (the per-frame driver) in a `git archive 72886ec` extract.
const SESSION_PER_FRAME: (&str, &str) = ("ce683a958730ddbd", "e9834facf22432ea");

fn registry() -> Registry {
    let mut registry = Registry::new();
    signal_std::register(&mut registry).unwrap();
    registry
}

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn hashes(render: &Render) -> (String, String) {
    (
        format!("{:016x}", render.audio_fnv1a64()),
        format!("{:016x}", render.log_fnv1a64()),
    )
}

/// How the frames are split into blocks.
#[derive(Clone, Copy, Debug)]
enum Partition {
    /// One frame per call, through `render_with`: the per-frame driver.
    PerFrame,
    Blocks(usize),
    Random(u64),
}

fn partitions() -> impl Iterator<Item = Partition> {
    SIZES
        .into_iter()
        .map(Partition::Blocks)
        .chain([Partition::Random(7)])
}

/// The configuration on `threads` threads: with more than one, every segment
/// of a plan with two tasks or more runs on the workers, one task per unit.
fn config(sample_rate: u32, seed: u64, threads: usize) -> EngineConfig {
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

/// Renders on workers in this file run one at a time, so that
/// [`WORKER_TASKS`] counts only theirs.
static THREADED: Mutex<()> = Mutex::new(());

/// Tasks a worker started in the threaded render now running.
static WORKER_TASKS: AtomicU64 = AtomicU64::new(0);

/// The task hook of a threaded render: the calling thread waits (up to
/// 100 ms) at the start of each job until a worker has started a task, so
/// that workers do run tasks even where the calling thread alone would be
/// quicker (release builds). Timing only: it changes no output.
fn workers_take_part(point: HookPoint) {
    match point {
        HookPoint::Enter { lane: 0 } => {
            let before = WORKER_TASKS.load(Ordering::SeqCst);
            let start = Instant::now();
            while WORKER_TASKS.load(Ordering::SeqCst) == before
                && start.elapsed() < Duration::from_millis(100)
            {
                std::hint::spin_loop();
            }
        }
        HookPoint::Task { lane, .. } if lane > 0 => {
            WORKER_TASKS.fetch_add(1, Ordering::SeqCst);
        }
        _ => {}
    }
}

/// Renders `frames` of `plan` split by `partition` on `threads` threads,
/// calling `before` (which returns the next frame it must run before) as
/// `render_blocks` does. With workers, asserts that they ran tasks.
fn render(
    plan: &ExecutionPlan,
    (sample_rate, seed, frames): (u32, u64, u64),
    partition: Partition,
    threads: usize,
    mut before: impl FnMut(&mut Engine) -> Result<Option<Frame>, EngineError>,
) -> Render {
    let registry = registry();
    let config = config(sample_rate, seed, threads);
    let mut engine = Engine::new(plan, &registry, config, Vec::new()).unwrap();
    let _threaded = (threads > 1).then(|| {
        engine.set_task_hook(Some(workers_take_part));
        THREADED.lock().unwrap_or_else(|e| e.into_inner())
    });
    let render = match partition {
        Partition::PerFrame => render_with(&mut engine, frames, |e| before(e).map(|_| ())),
        Partition::Blocks(k) => render_blocks(&mut engine, frames, k, before),
        Partition::Random(seed) => {
            let mut rng = SplitMix64::new(seed);
            render_blocks(&mut engine, frames, 256, |engine| {
                let next = before(engine)?;
                let cut = Frame(engine.next_frame().0 + 1 + rng.next_u64() % 256);
                Ok(Some(next.map_or(cut, |at| at.min(cut))))
            })
        }
    }
    .unwrap();
    assert_eq!(engine.log_overflows(), 0);
    assert_eq!(engine.input_overflows(), 0);
    if threads > 1 {
        let stats = engine.schedule_stats();
        assert!(stats.worker_tasks > 0, "{stats:?}");
    }
    render
}

/// The thread grid of M2.6-2's matrix (ADR 0019 §2): every thread count at
/// block sizes 1, 64 and 256.
fn thread_grid() -> impl Iterator<Item = (Partition, usize)> {
    THREADS
        .into_iter()
        .flat_map(|threads| THREAD_SIZES.map(|k| (Partition::Blocks(k), threads)))
}

/// Nothing was refused; and where the checked mode's exclusivity tracker is
/// compiled in (debug builds), it ran.
fn assert_no_violation() {
    let exclusivity = signal_engine::exclusivity();
    assert_eq!(exclusivity.violations, 0);
    if exclusivity.checked {
        assert!(exclusivity.claims > 0);
    }
}

fn project_matrix(
    name: &str,
    per_frame: (&str, &str),
    runs: impl Iterator<Item = (Partition, usize)>,
) {
    let project = Project::load(&repository().join("projects").join(name)).unwrap();
    let plan = project.plan(&registry()).unwrap().plan;
    let expected = (per_frame.0.to_owned(), per_frame.1.to_owned());
    for (partition, threads) in runs {
        let run = (project.sample_rate, project.seed, PROJECT_FRAMES);
        let rendered = render(&plan, run, partition, threads, |_| Ok(None));
        assert_eq!(
            hashes(&rendered),
            expected,
            "{name}, {partition:?}, {threads} threads"
        );
    }
}

/// AC1: the kick project at every block size equals the per-frame engine.
#[test]
fn kick_is_bit_identical_in_blocks() {
    project_matrix("kick", KICK_PER_FRAME, partitions().map(|p| (p, 1)));
}

/// M2.6-2 AC1: on 1, 2, 3, 4 and 8 threads at k = 1, 64 and 256, every
/// segment on the workers, the kick equals the per-frame engine.
#[test]
fn kick_is_bit_identical_on_threads() {
    project_matrix("kick", KICK_PER_FRAME, thread_grid());
    assert_no_violation();
}

/// M2.6-2 AC1: the pulse project (a loop through `std.delay`) likewise.
#[test]
fn pulse_is_bit_identical_on_threads() {
    project_matrix("pulse", PULSE_PER_FRAME, thread_grid());
    assert_no_violation();
}

/// AC1: the pulse project (a loop through `std.delay`) likewise.
#[test]
fn pulse_is_bit_identical_in_blocks() {
    project_matrix("pulse", PULSE_PER_FRAME, partitions().map(|p| (p, 1)));
}

/// The kick project with its `drums` instance repeated `n` times (every
/// connection to and from it repeated) and the copies summed by a tree of
/// 4-input `std.mix` into the sink: `signal bench`'s kick voices.
fn voices(n: usize) -> (ExecutionPlan, u32, u64) {
    let project = Project::load(&repository().join("projects/kick")).unwrap();
    let kick = &project.root;
    let drums = kick.instances.iter().find(|i| i.name == "drums").unwrap();
    let mut root = CompositeDef {
        instances: kick
            .instances
            .iter()
            .filter(|i| i.name != "drums")
            .cloned()
            .collect(),
        connections: Vec::new(),
        ..kick.clone()
    };
    let mut outputs: Vec<String> = Vec::new();
    for i in 0..n {
        let name = format!("drums_{i}");
        root.instances.push(InstanceDef {
            name: name.clone(),
            ..drums.clone()
        });
        outputs.push(format!("{name}.out"));
    }
    let connect = |from: &str, to: &str, scale| ConnectionDef {
        from: from.to_owned(),
        to: to.to_owned(),
        scale,
    };
    let mut sink_inputs = Vec::new();
    for c in &kick.connections {
        match (c.from.split_once('.'), c.to.split_once('.')) {
            (Some(("drums", _)), _) => sink_inputs.push(c.to.clone()),
            (_, Some(("drums", port))) => {
                for i in 0..n {
                    let to = format!("drums_{i}.{port}");
                    root.connections.push(connect(&c.from, &to, c.scale));
                }
            }
            _ => root.connections.push(c.clone()),
        }
    }
    let mut level = 0;
    while outputs.len() > 1 || level == 0 {
        let mut next = Vec::new();
        for (j, group) in outputs.chunks(4).enumerate() {
            let name = format!("mix_{level}_{j}");
            root.instances.push(InstanceDef {
                name: name.clone(),
                module: "std.mix".to_owned(),
                parameters: Default::default(),
                scope: None,
            });
            for (input, from) in ["a", "b", "c", "d"].iter().zip(group) {
                root.connections
                    .push(connect(from, &format!("{name}.{input}"), None));
            }
            next.push(format!("{name}.out"));
        }
        outputs = next;
        level += 1;
    }
    for to in sink_inputs {
        for from in &outputs {
            root.connections.push(connect(from, &to, None));
        }
    }
    let plan = build_plan(&root, &project.composites, &registry(), 0).unwrap();
    (plan, project.sample_rate, project.seed)
}

/// Frames of the 32-voice rows.
const VOICES_FRAMES: u64 = 20_000;

/// M2.6-2 AC1: a 32-voice kick (about 300 instances) on 1, 2, 3, 4 and 8
/// threads at k = 1, 64 and 256 equals its own per-frame render.
#[test]
fn thirty_two_kick_voices_are_bit_identical_on_threads() {
    let (plan, rate, seed) = voices(32);
    let run = (rate, seed, VOICES_FRAMES);
    let reference = hashes(&render(&plan, run, Partition::PerFrame, 1, |_| Ok(None)));
    for (partition, threads) in thread_grid() {
        let rendered = render(&plan, run, partition, threads, |_| Ok(None));
        assert_eq!(
            hashes(&rendered),
            reference,
            "32 voices, {partition:?}, {threads} threads"
        );
    }
    // The default schedule (tasks chained by cost) gives the same.
    let registry = registry();
    let mut engine = Engine::new(
        &plan,
        &registry,
        EngineConfig {
            threads: 8,
            ..EngineConfig::new(rate, seed)
        },
        Vec::new(),
    )
    .unwrap();
    let rendered =
        signal_output::render_blocks(&mut engine, VOICES_FRAMES, 256, |_| Ok(None)).unwrap();
    assert_eq!(hashes(&rendered), reference, "32 voices, default schedule");
    let stats = engine.schedule_stats();
    assert!(stats.tasks <= stats.units, "{stats:?}");
    assert_no_violation();
}

/// M2.10-5 AC5: under the default schedule (the worker budget on), 80 kick
/// voices get every thread on 2, 8, 12 (the real-time auto count of the
/// M5 Max) and 18 (all its performance cores); the kick alone, one voice,
/// does not get the 12. The values are the budget rule's for these plans
/// (`tasks.rs`, `worker_budget`), read back from the engine.
#[test]
fn eighty_kick_voices_get_every_thread() {
    let registry = registry();
    let budget = |plan: &ExecutionPlan, rate, seed, threads| {
        let config = EngineConfig {
            threads,
            ..EngineConfig::new(rate, seed)
        };
        let engine = Engine::new(plan, &registry, config, Vec::new()).unwrap();
        engine.schedule_stats().worker_budget
    };
    let (plan, rate, seed) = voices(80);
    for threads in [2, 8, 12, 18] {
        assert_eq!(budget(&plan, rate, seed, threads), threads, "80 voices");
    }
    let (kick, rate, seed) = voices(1);
    let one = budget(&kick, rate, seed, 12);
    assert!(one < 12, "one voice: {one}");
}

/// M2.10-6 AC4–AC6: in real time at 128-frame blocks (the real-time
/// default), the projects whose serial estimate fits in `SERIAL_SHARE` of
/// the block's period (the studio, kick, pulse, physical-av, 4 kick voices)
/// get one thread, so no worker is woken for them, while 80 kick voices
/// still get every thread on 2, 8 and 12 (17 or 18 on 18); also after a swap from the
/// kick to the 80 voices, as `prepare_swap` builds the budget again.
#[test]
fn in_real_time_light_projects_run_alone_and_eighty_voices_get_every_thread() {
    let registry = registry();
    let config = |rate, seed, threads| EngineConfig {
        threads,
        block_capacity: 128,
        realtime: true,
        ..EngineConfig::new(rate, seed)
    };
    let budget = |plan: &ExecutionPlan, rate, seed, threads| {
        let engine = Engine::new(plan, &registry, config(rate, seed, threads), Vec::new()).unwrap();
        engine.schedule_stats().worker_budget
    };
    for name in ["studio", "kick", "pulse", "physical-av"] {
        let project = Project::load(&repository().join("projects").join(name)).unwrap();
        let plan = project.plan(&registry).unwrap().plan;
        for threads in [12, 18] {
            let got = budget(&plan, project.sample_rate, project.seed, threads);
            assert_eq!(got, 1, "{name} on {threads} threads");
        }
    }
    let (four, rate, seed) = voices(4);
    assert_eq!(budget(&four, rate, seed, 12), 1, "4 voices");
    let (eighty, rate, seed) = voices(80);
    for threads in [2, 8, 12] {
        assert_eq!(budget(&eighty, rate, seed, threads), threads, "80 voices");
    }
    // On 18 the last thread is at the margin: the beats and the ghost notes
    // reach the voices through one `std.merge` (ADR 0054), a step every voice
    // waits for, so the 18th shortens the estimated block by less than it costs.
    let most = budget(&eighty, rate, seed, 18);
    assert!(most >= 17, "80 voices on 18 threads: {most}");
    let (kick, rate, seed) = voices(1);
    let mut engine = Engine::new(&kick, &registry, config(rate, seed, 12), Vec::new()).unwrap();
    assert_eq!(engine.schedule_stats().worker_budget, 1);
    let mut swap = engine.prepare_swap(&eighty, &registry).unwrap();
    engine.commit_swap(&mut swap, Frame(0)).unwrap();
    assert_eq!(engine.schedule_stats().worker_budget, 12, "after the swap");
}

/// A one-file project at 8 kHz.
fn project(instances: &str, connections: &str) -> Project {
    let text = format!(
        "schema_version = 1\n\n[project]\nname = \"loop\"\nsample_rate = 8000\nseed = 5\n\n\
         [instances]\n{instances}\n[wiring]\nconnections = [\n{connections}]\n"
    );
    Project::from_sources(vec![SourceFile {
        path: "project.toml".to_owned(),
        text,
    }])
    .unwrap()
}

fn signal(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_signal"))
        .args(args)
        .output()
        .expect("the signal binary runs")
}

/// C5: `signal render --block <k>` writes the same files as the default
/// (256), and block sizes outside 1–4096 are refused.
#[test]
fn render_block_option_changes_nothing_in_the_output() {
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("blocks");
    let _ = fs::remove_dir_all(&tmp);
    let kick = repository().join("projects/kick");
    let kick = kick.to_str().unwrap();
    let render_to = |name: &str, extra: &[&str]| {
        let out = tmp.join(name);
        let mut args = vec!["render", kick, "--frames", "20000", "--out"];
        args.push(out.to_str().unwrap());
        args.extend_from_slice(extra);
        let output = signal(&args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        out
    };
    let default = render_to("default", &[]);
    // M2.6-2 AC9: `--threads` (default 0, auto) changes nothing either.
    let options: [&[&str]; 6] = [
        &["--block", "1"],
        &["--block", "7"],
        &["--block", "4096"],
        &["--threads", "1"],
        &["--threads", "4"],
        &["--threads", "3", "--block", "64"],
    ];
    for option in options {
        let k = option.join(" ");
        let other = render_to(&k.replace(' ', "_"), option);
        for file in ["audio.wav", "log.jsonl"] {
            let bytes = |dir: &Path| fs::read(dir.join(file)).unwrap();
            assert!(bytes(&other) == bytes(&default), "--block {k}: {file}");
        }
        // The manifest's provenance names the build; its hashes must match.
        let manifest_hashes = |dir: &Path| {
            fs::read_to_string(dir.join("manifest.json"))
                .unwrap()
                .lines()
                .filter(|l| l.contains("fnv1a64") || l.contains("\"frames\""))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            manifest_hashes(&other),
            manifest_hashes(&default),
            "--block {k}: manifest"
        );
    }
    for k in ["0", "4097"] {
        let out = tmp.join("refused");
        let output = signal(&[
            "render",
            kick,
            "--frames",
            "10",
            "--out",
            out.to_str().unwrap(),
            "--block",
            k,
        ]);
        assert!(!output.status.success(), "--block {k} is refused");
        assert!(!out.exists());
    }
}

/// [`render`] with the vector outputs `taps` snapshotted
/// ([`render_blocks_tapped`]); the per-frame partition runs blocks of one
/// frame.
fn render_tapped(
    plan: &ExecutionPlan,
    (sample_rate, seed, frames): (u32, u64, u64),
    partition: Partition,
    threads: usize,
    mut before: impl FnMut(&mut Engine) -> Result<Option<Frame>, EngineError>,
    taps: &[VectorTap],
) -> (Render, Vec<VectorTrack>) {
    let registry = registry();
    let config = config(sample_rate, seed, threads);
    let mut engine = Engine::new(plan, &registry, config, Vec::new()).unwrap();
    let _threaded = (threads > 1).then(|| {
        engine.set_task_hook(Some(workers_take_part));
        THREADED.lock().unwrap_or_else(|e| e.into_inner())
    });
    // `before` swaps nothing here: the one plan is every version's.
    let plans = std::slice::from_ref(plan);
    let rendered = match partition {
        Partition::PerFrame => render_blocks_tapped(&mut engine, frames, 1, before, taps, plans),
        Partition::Blocks(k) => render_blocks_tapped(&mut engine, frames, k, before, taps, plans),
        Partition::Random(seed) => {
            let mut rng = SplitMix64::new(seed);
            let cut = |engine: &mut Engine| {
                let next = before(engine)?;
                let cut = Frame(engine.next_frame().0 + 1 + rng.next_u64() % 256);
                Ok(Some(next.map_or(cut, |at: Frame| at.min(cut))))
            };
            render_blocks_tapped(&mut engine, frames, 256, cut, taps, plans)
        }
    }
    .unwrap();
    assert_eq!(engine.log_overflows(), 0);
    assert_eq!(engine.input_overflows(), 0);
    if threads > 1 {
        let stats = engine.schedule_stats();
        assert!(stats.worker_tasks > 0, "{stats:?}");
    }
    rendered
}

fn tap(port: &str, rows: usize, decimation: u64) -> VectorTap {
    VectorTap {
        port: port.parse().unwrap(),
        rows,
        decimation,
    }
}

/// M2.8-7, operator-request:007 condition 3: an event into `std.count` acts
/// on a divisor-800 type at the first tick at or after its frame, once,
/// whatever the partition or thread count. Particles that live for a minute
/// count the emissions: +1 at 0; +3 at 800 (frames 1, 799, 800); +3 at
/// 1600 (801, 1599, 1600); none at 2400; +6 at 3200 (2405 and five at 3000).
#[test]
fn events_act_at_the_first_tick_at_or_after_their_frame() {
    let project = project_at(
        48_000,
        "c = { module = \"std.count\" }\n\
         p = { module = \"std.particles\", lifetime_s = 60, gravity = 0 }\n\
         out = { module = \"std.audio_out\" }\n",
        "  { from = \"c.window\", to = \"p.emit\" },\n",
    );
    let plan = project.plan(&registry()).unwrap().plan;
    let mut frames: Vec<u64> = vec![0, 1, 799, 800, 801, 1599, 1600, 2405];
    frames.extend([3000; 5]);
    let run = |partition, threads| {
        let mut next = 0;
        let before = |engine: &mut Engine| {
            engine.reclaim_externals().for_each(drop);
            let now = engine.next_frame().0;
            while let Some(&at) = frames.get(next).filter(|&&at| at == now) {
                next += 1;
                let event = ExternalEvent {
                    frame: Frame(at),
                    sequence: next as u64,
                    target: "/c.in".parse().unwrap(),
                    payload: EventPayload::Trigger,
                };
                engine.push_external(event).unwrap();
            }
            Ok(frames.get(next).map(|&at| Frame(at)))
        };
        // At the port's ticks: a tap between them is refused (M2.8-9).
        let taps = [tap("/p.life", 64, 800)];
        let (_, tracks) =
            render_tapped(&plan, (48_000, 5, 4_000), partition, threads, before, &taps);
        tracks[0]
            .snapshots
            .iter()
            .map(|(frame, life)| (frame.0, life.iter().filter(|&&l| l > 0.0).count()))
            .collect::<Vec<_>>()
    };
    let live = run(Partition::Blocks(1), 1);
    // Tick by tick: the count changes at the ticks the events reach.
    let changes: Vec<(u64, usize)> = live
        .windows(2)
        .filter(|w| w[0].1 != w[1].1)
        .map(|w| (w[1].0, w[1].1))
        .collect();
    assert_eq!(live[0], (0, 1));
    assert_eq!(changes, vec![(800, 4), (1600, 7), (3200, 13)]);
    for (partition, threads) in [
        (Partition::Blocks(3), 1),
        (Partition::Blocks(64), 1),
        (Partition::Blocks(256), 1),
        (Partition::Random(11), 1),
        (Partition::Blocks(1), 4),
        (Partition::Blocks(64), 4),
    ] {
        assert_eq!(
            run(partition, threads),
            live,
            "{partition:?}, {threads} threads"
        );
    }
}

/// M2.8-7 AC1: the physical-av demo, its visual-rate types and the count
/// bridge included, is bit-identical in every partition and on workers:
/// the audio, the log and every row of every vector output at every tick
/// (the bridge readings every frame, the audio membrane's 256 rows every 97
/// frames). The visual streams move, so the comparison is not of zeros.
#[test]
fn physical_av_is_bit_identical_in_blocks_and_on_threads() {
    let project = Project::load(&repository().join("projects/physical-av")).unwrap();
    let plan = project.plan(&registry()).unwrap().plan;
    let taps = [
        tap("/membrane_v.z", 256, 800),
        tap("/sparks.pos", 128, 800),
        tap("/sparks.vel", 128, 800),
        tap("/sparks.life", 64, 800),
        tap("/bodies.bodies", 24, 800),
        tap("/bodies.vel", 12, 800),
        tap("/hits.window", signal_std::BRIDGE_ROWS, 1),
        tap("/kicks.window", signal_std::BRIDGE_ROWS, 1),
        tap("/membrane_a.z", 256, 97),
    ];
    let run = (project.sample_rate, project.seed, 96_000);
    let (reference, tracks) =
        render_tapped(&plan, run, Partition::Blocks(1), 1, |_| Ok(None), &taps);
    for (track, tap) in tracks.iter().zip(&taps) {
        let first = &track.snapshots[0].1;
        let moving = track.snapshots.iter().any(|(_, rows)| rows != first);
        assert!(moving, "{} never changes", tap.port);
        assert_eq!(
            track.snapshots.len() as u64,
            96_000_u64.div_ceil(tap.decimation)
        );
    }
    let bits = |t: &VectorTrack| -> Vec<(u64, Vec<u64>)> {
        t.snapshots
            .iter()
            .map(|(f, rows)| (f.0, rows.iter().map(|x| x.to_bits()).collect()))
            .collect()
    };
    let runs = partitions().map(|p| (p, 1)).chain(
        [2, 4, 8]
            .into_iter()
            .flat_map(|t| [64, 256].map(|k| (Partition::Blocks(k), t))),
    );
    for (partition, threads) in runs {
        let (rendered, other) = render_tapped(&plan, run, partition, threads, |_| Ok(None), &taps);
        assert_eq!(
            hashes(&rendered),
            hashes(&reference),
            "{partition:?}, {threads} threads"
        );
        for ((a, b), tap) in tracks.iter().zip(&other).zip(&taps) {
            assert!(
                bits(a) == bits(b),
                "{}: {partition:?}, {threads} threads",
                tap.port
            );
        }
    }
    assert_no_violation();
}

/// A one-file project at `rate`.
fn project_at(rate: u32, instances: &str, connections: &str) -> Project {
    let text = format!(
        "schema_version = 1\n\n[project]\nname = \"bridge\"\nsample_rate = {rate}\nseed = 5\n\n\
         [instances]\n{instances}\n[wiring]\nconnections = [\n{connections}]\n"
    );
    Project::from_sources(vec![SourceFile {
        path: "project.toml".to_owned(),
        text,
    }])
    .unwrap()
}
