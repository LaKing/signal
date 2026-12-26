//! How an engine runs ([`EngineConfig`], [`Schedule`]), and what it is handed.

use std::{fmt, mem};

use signal_core::{
    Direction, Event, EventPayload, Frame, InstanceAddress, LossCause, PortAddress, PortShape,
};
use signal_graph::ExecutionPlan;

use super::EVENTS_PER_FRAME;
use crate::log::LogRecord;
use crate::tasks::TASK_MIN_NS;
use crate::wake::RtPolicy;

/// The most bytes the value buffers of one plan state may take
/// ([`footprint`], `docs/semantics.md` §16): 2 GiB. They hold a value per
/// row and frame of the block and are written every block, so they are
/// memory the plan really uses. Within the graph's row budget
/// (`signal_graph::MAX_PLAN_ROWS`) they take at most 1 GiB at the default
/// block capacity; a larger capacity reaches this sooner.
pub const MAX_PREPARED_BYTES: usize = 1 << 31;

/// The most bytes all the frame-sized buffers of one plan state may
/// reserve ([`footprint`]): 64 GiB. Beyond the value buffers, these are the
/// event and log capacities, sized for 16 events per frame on every event
/// output and connection: address space a block touches only as events
/// arrive (the largest benchmark project, `signal bench --write-voices 4096`,
/// reserves about 11 GiB at the default block capacity and keeps about
/// 0.6 GiB resident). A real-time run keeps a second plan state, the
/// control side's mirror, under the same budgets.
pub const MAX_RESERVED_BYTES: usize = 1 << 36;

/// Upper estimates of the bytes that the frame-sized buffers of `plan`'s
/// state take at block capacity `capacity` with `threads` lanes: (value
/// buffers, everything), each `None` when it overflows. Per frame, the value
/// buffers hold a value per row (outputs, signal inputs, parameter rows) and
/// one call's rows and a modulation per lane; the rest is 16 events per
/// event output (emitted and its sink) and per event connection (delivered,
/// then logged by the block and by a task), and a log record per instance
/// (two with workers). What a primitive allocates itself in `prepare` is
/// its own, bounded by its type (`module-contract.md`). Checked before
/// anything is created or allocated for the plan.
pub(super) fn footprint(
    plan: &ExecutionPlan,
    capacity: usize,
    threads: usize,
) -> (Option<usize>, Option<usize>) {
    let (value, event, record) = (
        mem::size_of::<f64>(),
        mem::size_of::<Event>(),
        mem::size_of::<LogRecord>(),
    );
    let mut rows = Some(0usize);
    let mut event_outputs = 0usize;
    // The most rows of any one instance: signal inputs, parameters, outputs.
    let mut most = [0usize; 3];
    for instance in &plan.instances {
        let descriptor = instance.descriptor;
        let mut own = [0usize, descriptor.parameters.len(), 0];
        for p in descriptor.ports {
            match (p.direction, p.shape) {
                (Direction::Out, PortShape::Events) => event_outputs += 1,
                (Direction::In, shape) => own[0] = own[0].saturating_add(shape.rows()),
                (Direction::Out, shape) => own[2] = own[2].saturating_add(shape.rows()),
            }
        }
        for (m, o) in most.iter_mut().zip(own) {
            *m = (*m).max(o);
            rows = rows.and_then(|r| r.checked_add(o));
        }
    }
    let event_connections = plan
        .sources
        .values()
        .flatten()
        .filter(|s| s.shape == PortShape::Events)
        .count();
    let values = || {
        let lane = most.iter().try_fold(1usize, |sum, &m| sum.checked_add(m))?;
        rows?
            .checked_add(lane.checked_mul(threads)?)?
            .checked_mul(value)?
            .checked_mul(capacity)
    };
    let values = values();
    let all = || {
        let events = event_outputs
            .checked_mul(2 * event)?
            .checked_add(event_connections.checked_mul(event + 2 * record)?)?
            .checked_mul(EVENTS_PER_FRAME)?;
        let log = plan.instances.len().checked_mul(2 * record)?;
        events
            .checked_add(log)?
            .checked_mul(capacity)?
            .checked_add(values?)
    };
    (values, all())
}

/// When a segment runs on several threads (ADR 0019 §2): thresholds that
/// change the timing, never the output. Documented in `docs/benchmarks.md`.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule {
    /// A task takes further units while its estimate is below this, in ns
    /// per 256-frame block (0: one task per unit).
    pub task_min_ns: u64,
    /// A segment runs on the workers only if the plan's estimate times its
    /// frames reaches this, in ns.
    pub parallel_min_ns: u64,
    /// A segment runs on the workers only if it has at least this many frames.
    pub min_frames: usize,
    /// How long an idle worker spins before it parks, in ns (at most 3 ms,
    /// whatever is asked: `docs/realtime-rules.md` "Wake policies").
    pub spin_ns: u64,
    /// How idle workers wait and are woken (M2.7-1; `park50` is the
    /// behaviour before it). [`realtime`](crate::realtime) sets it from
    /// [`RealtimeConfig::rt`](crate::RealtimeConfig::rt).
    pub policy: RtPolicy,
    /// The workers' computation budget per period, in ns: what `budget-spin`
    /// spins within. Non-zero under `budget-spin`, it supersedes `spin_ns`
    /// (so `signal bench --rt-schedule spin=…` has no effect there); 0 is
    /// none, and `budget-spin` then spins `spin_ns`.
    pub budget_ns: u64,
    /// Keep the wake-up trace ([`Engine::wake_stats`]).
    pub trace: bool,
    /// Use only the worker budget of each plan (M2.10-5): the threads its
    /// estimated schedule can use (`docs/realtime-rules.md` "Worker
    /// threads"); the other workers are never woken and never join a job.
    /// False: every worker, as before M2.10-5. Timing only.
    pub plan_budget: bool,
}

impl Schedule {
    /// The documented thresholds.
    pub const DEFAULT: Schedule = Schedule {
        task_min_ns: TASK_MIN_NS,
        parallel_min_ns: 50_000,
        min_frames: 16,
        spin_ns: 50_000,
        policy: RtPolicy::Park50,
        budget_ns: 0,
        trace: false,
        plan_budget: true,
    };

    /// Every segment of every plan with two tasks or more on all the
    /// workers, one task per unit: for tests and the bench.
    pub const FORCED: Schedule = Schedule {
        task_min_ns: 0,
        parallel_min_ns: 0,
        min_frames: 1,
        plan_budget: false,
        ..Schedule::DEFAULT
    };

    /// The schedule a real-time engine of `threads` threads with device
    /// period `period_ns` uses ([`realtime`](crate::realtime)): the default,
    /// workers parking after 50 µs. M2.6-5 measured spinning through the
    /// period in the sandbox (no real-time scheduling) and found the tail far
    /// shorter, but on the device, with the workers in the audio workgroup,
    /// it caused thousands of xruns (80 voices: 4 060 in 15 s against 0), most
    /// likely because the system throttles real-time threads that exceed
    /// their computation budget. Operator decision at the M2.6-5 checkpoint:
    /// keep the default until a device-measured policy beats it
    /// (`docs/benchmarks.md` "Real-time wake-up tail"). [`Schedule::spinning`]
    /// keeps the measured variant for `signal bench`.
    pub fn realtime(period_ns: u64, threads: usize) -> Schedule {
        let _ = (period_ns, threads);
        Schedule::DEFAULT
    }

    /// Idle workers spin through the device period `period_ns` (at most 3 ms)
    /// before they park: the M2.6-5 candidate, measured but not the default.
    pub fn spinning(period_ns: u64) -> Schedule {
        Schedule {
            spin_ns: period_ns,
            ..Schedule::DEFAULT
        }
    }
}

/// What a run is prepared for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineConfig {
    /// The master rate in frames per second (the project sample rate).
    pub sample_rate: u32,
    /// The master seed; each instance's stream is `RngStream::derive(seed, address)`,
    /// except under a scope root, where its plan instance's stream key decides
    /// (ADR 0035 §4).
    pub seed: u64,
    /// The capacity of each incremental input queue: pushed external events
    /// ([`Engine::push_external`](crate::engine::Engine::push_external)) and pushed edits ([`Engine::push_suspend`](crate::engine::Engine::push_suspend)).
    pub queue_capacity: usize,
    /// The most frames [`Engine::run_block`](crate::engine::Engine::run_block) runs at once, and the `max_frames`
    /// every primitive is prepared with. A performance setting: it never
    /// changes the output.
    pub block_capacity: usize,
    /// The threads a block runs on, the calling thread included: 1 runs no
    /// workers, 0 means the machine's performance cores
    /// ([`performance_cores`](crate::performance_cores), read once; one
    /// fewer in real time, [`realtime_threads`](crate::realtime_threads)). A
    /// machine setting: it never changes the output, and never appears in a
    /// project. [`Engine::config`](crate::engine::Engine::config) reports the resolved number.
    pub threads: usize,
    /// Whether the engine runs in real time ([`realtime`](crate::realtime) sets
    /// it). A module with a declared latency (ADR 0019 §3) is then never
    /// waited for: a result not ready when due is a `late_result` fault.
    /// Offline (`false`) the engine waits for it, so renders stay exact.
    /// In real time a plan light enough for the calling thread alone gets a
    /// worker budget of 1 (`docs/realtime-rules.md` "The worker budget");
    /// timing only.
    pub realtime: bool,
    /// Real time (M2.7-4): with each `delivered` boundary record, also carry
    /// the latent module's delivered result
    /// ([`delivered_result`](signal_core::StateOutputPrimitive::delivered_result)),
    /// for a session recorded with `--record-boundary-data`.
    pub record_boundary_data: bool,
    /// Offline exact replay (M2.7-4, `docs/semantics.md` §15): every due
    /// result of a latent module follows the outcome pushed with
    /// [`Engine::push_boundary`](crate::engine::Engine::push_boundary) instead of being waited for.
    pub scripted_boundaries: bool,
    /// When segments run on the workers (tests and the bench).
    #[doc(hidden)]
    pub schedule: Schedule,
}

impl EngineConfig {
    /// The default [`queue_capacity`](crate::EngineConfig::queue_capacity).
    pub const DEFAULT_QUEUE_CAPACITY: usize = 4096;

    /// The default [`block_capacity`](crate::EngineConfig::block_capacity).
    pub const DEFAULT_BLOCK_CAPACITY: usize = 256;

    /// A configuration with the default queue and block capacities.
    pub fn new(sample_rate: u32, seed: u64) -> EngineConfig {
        EngineConfig {
            sample_rate,
            seed,
            queue_capacity: EngineConfig::DEFAULT_QUEUE_CAPACITY,
            block_capacity: EngineConfig::DEFAULT_BLOCK_CAPACITY,
            threads: 1,
            schedule: Schedule::DEFAULT,
            realtime: false,
            record_boundary_data: false,
            scripted_boundaries: false,
        }
    }
}

/// A recorded outcome of a latent module's due block, pushed for an exact
/// replay ([`Engine::push_boundary`](crate::engine::Engine::push_boundary), M2.7-4).
#[derive(Clone, Debug, PartialEq)]
pub enum Scripted {
    /// The result was missed: the engine asks `due` once, without waiting,
    /// and then calls `miss`, as in real time. With the recorded cause, if
    /// the run recorded one (M2.7-5), which the replay logs as it was.
    Missed(Option<LossCause>),
    /// The result was delivered: with the recorded words, which the module
    /// shows in place of its device's; without, the engine waits for it.
    /// With the recorded hash (M2.7-8), the result shown is checked against
    /// it ([`take_boundary_hash_mismatch`](crate::Engine::take_boundary_hash_mismatch)).
    Delivered {
        /// The recorded words, if the session has them.
        words: Option<Box<[f32]>>,
        /// The recorded FNV-1a 64 of the result
        /// ([`fnv1a64_words`](signal_core::fnv1a64_words)); none in a session
        /// written before hashes.
        fnv1a64: Option<u64>,
    },
}

/// A pushed boundary outcome with its frame.
#[derive(Debug)]
pub(super) struct PushedBoundary {
    pub(super) at: Frame,
    pub(super) instance: InstanceAddress,
    pub(super) outcome: Scripted,
}

/// A pushed boundary outcome of the current block, resolved to its instance.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StagedBoundary {
    pub(super) slot: usize,
    pub(super) frame: Frame,
    /// Its index in the engine's queue of pushed outcomes.
    pub(super) entry: usize,
}

/// An event from outside the graph (ADR 0016 §3): from the session log, the CLI
/// or a test. Same-frame external events are delivered in `sequence` order,
/// before any module-emitted event.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalEvent {
    /// The frame it is stamped for.
    pub frame: Frame,
    /// Its log sequence number, unique among the external events of a run.
    pub sequence: u64,
    /// An event input port or a parameter of a primitive instance.
    pub target: PortAddress,
    /// The event.
    pub payload: EventPayload,
}

/// [`Engine::push_external`](crate::engine::Engine::push_external) found its queue full; the event is handed back.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalFull(pub ExternalEvent);

/// [`Engine::push_suspend`](crate::engine::Engine::push_suspend) or [`Engine::push_resume`](crate::engine::Engine::push_resume) found the edit queue
/// full; the address is handed back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditFull(pub InstanceAddress);

impl fmt::Display for ExternalFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "external event queue full (sequence {})",
            self.0.sequence
        )
    }
}

impl std::error::Error for ExternalFull {}

impl fmt::Display for EditFull {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "edit queue full ({})", self.0)
    }
}

impl std::error::Error for EditFull {}
