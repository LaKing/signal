//! The executor (ADR 0016), run in blocks of *k* frames (ADR 0019 §1):
//! instantiation, the frame phases, event delivery in canonical order,
//! parameter bases, suspension, the fault guard, plan swaps and incremental
//! input (ADR 0006). A block's output is bit-identical to running its frames
//! one at a time. Normative description: `docs/semantics.md` (§13 for blocks).
//!
//! Every buffer is sized in [`Engine::new`] or [`Engine::prepare_swap`];
//! [`Engine::run_block`], [`Engine::commit_swap`], the `push_*` methods and
//! [`Engine::drain_log`] allocate, free, lock, perform I/O and panic nowhere
//! (`docs/realtime-rules.md`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::mem;
use std::ops::Range as Span;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use signal_core::{
    BlockLatency, Combine, DirectPrimitive, Direction, Due, Event, EventPayload, EventSink,
    Feedthrough, Frame, Inputs, InstanceAddress, LossCause, MAX_VECTOR_WIDTH, ModuleDescriptor,
    Outputs, PortAddress, PortKind, PortShape, PrepareContext, Primitive, Range, Registry,
    Reproducibility, RngStream, SinkKind, SourceKind, StateOutputPrimitive, Table, fnv1a64_words,
};
use signal_graph::ExecutionPlan;

use crate::cores::performance_cores;
use crate::error::EngineError;
use crate::fade::{FAULT_FADE_FRAMES, Fade, fade_frames, fade_in, fade_out};
use crate::log::{
    DiscardReason, EngineFailure, FailureReason, FaultReason, InstanceId, LineSource, LogLine,
    LogRecord, LogSource, PortId,
};
use crate::manifest::SameMachine;
use crate::parameter::{Applied, Base, effective};
use crate::pool::{Pool, Workers};
use crate::realtime::HangProbe;
use crate::shared::{Access, CallView, Job, Layout, Parts, PlanCells, Reader, Window, caught};
#[cfg(feature = "test-hooks")]
use crate::shared::{Armed, HookPoint, Refuse};
use crate::sink::Sink;
use crate::source::Source;
use crate::tasks::{DEFAULT_COST_NS, TASK_MIN_NS, Tasks, tasks};
use crate::units::{GroupSpec, Unit, Units, grouped};
use crate::wake::{MakeWaiter, RtPolicy, WakeStats};

mod guard;
mod plan;
mod run;
mod sources;
mod swap;
mod whole;

use guard::*;
pub(crate) use plan::PlanState;
use plan::*;
use run::*;
use sources::*;
pub use swap::PreparedSwap;
pub(crate) use swap::{SwapTarget, prepare_swap};
use whole::*;

/// Events an event output keeps per frame: the contract suite's 16 events per
/// frame. More in one frame is an `event_overflow` fault at that frame.
const EVENTS_PER_FRAME: usize = 16;

/// The staged external events one task's log has room for in a parallel
/// segment: the block capacity *K*.
fn task_spare(capacity: usize) -> usize {
    capacity
}

/// The fault guard trips on an output value whose magnitude exceeds this.
const FAULT_MAGNITUDE: f64 = 1e6;

/// The next engine's identity: a prepared swap commits only to its own engine.
static NEXT_ENGINE_ID: AtomicU64 = AtomicU64::new(0);

/// The most threads an engine runs a block on.
const MAX_THREADS: usize = 1024;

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
fn footprint(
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
    /// ([`Engine::push_external`]) and pushed edits ([`Engine::push_suspend`]).
    pub queue_capacity: usize,
    /// The most frames [`Engine::run_block`] runs at once, and the `max_frames`
    /// every primitive is prepared with. A performance setting: it never
    /// changes the output.
    pub block_capacity: usize,
    /// The threads a block runs on, the calling thread included: 1 runs no
    /// workers, 0 means the machine's performance cores
    /// ([`performance_cores`](crate::performance_cores), read once; one
    /// fewer in real time, [`realtime_threads`](crate::realtime_threads)). A
    /// machine setting: it never changes the output, and never appears in a
    /// project. [`Engine::config`] reports the resolved number.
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
    /// [`Engine::push_boundary`] instead of being waited for.
    pub scripted_boundaries: bool,
    /// When segments run on the workers (tests and the bench).
    #[doc(hidden)]
    pub schedule: Schedule,
}

impl EngineConfig {
    /// The default [`queue_capacity`](EngineConfig::queue_capacity).
    pub const DEFAULT_QUEUE_CAPACITY: usize = 4096;

    /// The default [`block_capacity`](EngineConfig::block_capacity).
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
/// replay ([`Engine::push_boundary`], M2.7-4).
#[derive(Clone, Debug, PartialEq)]
pub enum Scripted {
    /// The result was missed: the engine asks `due` once, without waiting,
    /// and then calls `miss`, as in real time. With the recorded cause, if
    /// the run recorded one (M2.7-5), which the replay logs as it was.
    Missed(Option<LossCause>),
    /// The result was delivered: with the recorded words, which the module
    /// shows in place of its device's; without, the engine waits for it.
    /// With the recorded hash (M2.7-8), the result shown is checked against
    /// it ([`take_boundary_hash_mismatch`](Engine::take_boundary_hash_mismatch)).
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
struct PushedBoundary {
    at: Frame,
    instance: InstanceAddress,
    outcome: Scripted,
}

/// A pushed boundary outcome of the current block, resolved to its instance.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StagedBoundary {
    slot: usize,
    frame: Frame,
    /// Its index in the engine's queue of pushed outcomes.
    entry: usize,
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

/// [`Engine::push_external`] found its queue full; the event is handed back.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalFull(pub ExternalEvent);

/// [`Engine::push_suspend`] or [`Engine::push_resume`] found the edit queue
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

/// Inputs that reached the engine and had no effect, and so are not in the log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputDiscards {
    /// External events whose target, or edits whose instance, is not in the
    /// plan running at their effective frame (or takes no events).
    pub unrouted: u64,
    /// External events with a non-finite `set` or `ramp` value, and edits that
    /// do not fit the instance's state (a suspend of a suspended instance, a
    /// resume of a running one, a second edit of an instance in one frame).
    pub invalid: u64,
}

/// A parameter's base and effective value after the last frame its instance ran.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParameterValue {
    /// The base: set by `set` and `ramp` events, never clamped (ADR 0016 §4a).
    pub base: f64,
    /// The value the module received: base combined with modulation, clamped.
    pub effective: f64,
}

/// What a port is, with its index in the engine's buffer for that group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    SignalIn(usize),
    EventIn(usize),
    SignalOut(usize),
    EventOut(usize),
    Param(usize),
}

/// How an instance takes part in a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Running,
    Suspended,
    Muted,
    /// Its sleep group is asleep (ADR 0044 §11, `docs/semantics.md` §17):
    /// not called, its time stopped, its parameters keeping time.
    Asleep,
}

/// An instance: its feedthrough class, its buffer ranges and its state.
#[derive(Debug)]
pub(crate) struct Slot {
    feedthrough: Feedthrough,
    /// The external effect its descriptor declares, if any (ADR 0022: the
    /// engine hands a sink's inputs to the driver's output, whatever the
    /// kind).
    sink: Option<SinkKind>,
    /// The external origin its descriptor declares, if any (ADR 0038 §7:
    /// the driver writes its external rows, one per signal output row).
    source: Option<SourceKind>,
    /// Its external rows in the plan's external buffer (a source's; empty
    /// for every other instance).
    external: Span<usize>,
    /// Declares a latency (ADR 0019 §3): asked [`StateOutputPrimitive::due`]
    /// before each `emit`.
    latent: bool,
    /// Its declared latency, which says which of its frames are due.
    latency: Option<BlockLatency>,
    /// A latent instance's frames run (absorbed) since it was prepared: the
    /// module counts its blocks the same way (`module-contract.md`).
    latent_frames: u64,
    /// The words its delivered result has at most
    /// ([`StateOutputPrimitive::result_words`]); 0 without one.
    result_words: usize,
    signal_in: Span<usize>,
    event_in: Span<usize>,
    signal_out: Span<usize>,
    event_out: Span<usize>,
    params: Span<usize>,
    suspended: bool,
    /// Muted by the fault guard; the frames since, the fault fade's position.
    fault: Option<u64>,
    fade: Fade,
    discards: u64,
    suspension_discards: u64,
    /// The frame of the last edit applied: at most one edit per frame.
    edited_at: Option<Frame>,
    /// The events delivered to its event inputs in the current call, at
    /// in-call offsets, and where each input's end in them.
    events: Vec<Event>,
    ends: Vec<usize>,
    /// Its rate divisor *d* (M2.8-6, `docs/semantics.md` §16): it is called
    /// on the frames that are multiples of *d* only.
    divisor: u64,
    /// For *d* > 1: what it wrote at its last tick, per signal output row
    /// (0 before its first), which its outputs hold between ticks. Empty for
    /// *d* = 1.
    hold: Vec<f64>,
    /// Its table (ADR 0028 §4), handed to every call. A swap that changes it
    /// builds a new slot with the new one; the old one leaves with the old
    /// plan, dropped off the real-time thread.
    table: Option<Table>,
    /// Per port of its descriptor, whether the plan connects anything to it
    /// (ADR 0033), handed to every call. Built with the slot, so a swap that
    /// connects or disconnects an input changes it with the plan.
    connected: Vec<bool>,
    /// ADR 0037 §6: per port of its descriptor, whether a swap since its
    /// last call changed the port's sources; handed to its next call only
    /// ([`fresh`](Slot::fresh)), then cleared.
    sources_changed: Vec<bool>,
    /// A swap changed some port's sources since its last call.
    fresh: bool,
    /// Its sleep group (ADR 0044 §11), if it is a member of one.
    group: Option<usize>,
    /// Its sleep group is asleep for the frames being run: set by the
    /// group's unit before each of its sub-blocks (ADR 0044 §11).
    asleep: bool,
}

impl Slot {
    fn mode(&self) -> Mode {
        if self.fault.is_some() {
            Mode::Muted
        } else if self.suspended {
            Mode::Suspended
        } else if self.asleep {
            Mode::Asleep
        } else {
            Mode::Running
        }
    }
}

/// A sleep group of a running plan (ADR 0044 §11, `docs/semantics.md`
/// §17): what its unit reads. Domain-free: frames, ports and exact zero.
#[derive(Debug)]
pub(crate) struct Group {
    /// Its members address, driver and rest length: a swap keeps the state
    /// of a group with the same three.
    key: (InstanceAddress, PortAddress, u64),
    /// Its members.
    members: Vec<usize>,
    /// The driver's output row.
    driver: usize,
    /// The rest length *R* in frames, at least 1.
    rest: u64,
    /// Its boundary outputs, the rows read outside it: (member, row).
    boundary: Vec<(usize, usize)>,
    /// Its members' event inputs: the target, and its sources with the
    /// instance that owns each, in canonical order.
    inputs: Vec<(PortId, Vec<(usize, EventSource)>)>,
    /// Its members' parameters, and the sinks outside it that send events
    /// to them.
    params: Vec<PortId>,
    param_sources: Vec<usize>,
}

/// A sleep group's state between blocks: written only by the task running
/// its unit, and by the engine between blocks (a swap).
#[derive(Debug, Default)]
pub(crate) struct GroupState {
    asleep: AtomicBool,
    /// Its quiet frames, up to the last frame run, saturating.
    quiet: AtomicU64,
    /// Asleep with its members' rows made the asleep rows over the whole
    /// block capacity and nothing due for them: its unit touches none.
    rested: AtomicBool,
}

/// An event source port of an input, with its number of connections to that
/// input: duplicate connections each deliver every event.
#[derive(Clone, Copy, Debug)]
struct EventSource {
    sink: usize,
    port: PortId,
    copies: usize,
}

/// Adds a connection from `port` (sink `sink`) to `sources`, which are in
/// canonical order. A duplicate connection adds a copy to the existing entry,
/// so its events stay in the source's emission order (ADR 0016 §3).
fn add_event_source(sources: &mut Vec<EventSource>, sink: usize, port: PortId) {
    match sources.iter_mut().find(|s| s.sink == sink) {
        Some(source) => source.copies += 1,
        None => sources.push(EventSource {
            sink,
            port,
            copies: 1,
        }),
    }
}

/// The number of connections behind `sources`, duplicates included.
fn connections(sources: &[EventSource]) -> usize {
    sources.iter().map(|s| s.copies).sum()
}

/// An event input port and its event sources in canonical order.
#[derive(Debug)]
struct EventInput {
    port: PortId,
    sources: Vec<EventSource>,
}

/// A parameter: its base, how it combines, and its sources in canonical order.
#[derive(Debug)]
pub(crate) struct Param {
    port: PortId,
    base: Base,
    combine: Combine,
    range: Range,
    /// Signal sources: (output, scale).
    modulation: Vec<(usize, f64)>,
    /// Modulation held from sources removed by a plan swap, used while the
    /// parameter has no signal sources (`docs/semantics.md` §12).
    held_modulation: Option<f64>,
    /// Event sources, in canonical order.
    events: Vec<EventSource>,
}

/// An external event of the current block, resolved to its target port.
#[derive(Clone, Copy, Debug)]
struct Staged {
    target: usize,
    /// The frame it is delivered at, as an index into the block.
    frame: usize,
    sequence: u64,
    /// Up-front events sort before pushed ones of the same target and sequence.
    pushed: bool,
    ordinal: u64,
    payload: EventPayload,
}

/// A pushed external event and its effective frame.
#[derive(Debug)]
struct Queued {
    at: Frame,
    ordinal: u64,
    event: ExternalEvent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Suspend,
    Resume,
}

/// An edit scheduled with [`Engine::suspend`] or [`Engine::resume`].
#[derive(Debug)]
struct ScheduledEdit {
    frame: Frame,
    kind: EditKind,
    instance: InstanceAddress,
}

/// An edit pushed with [`Engine::push_suspend`] or [`Engine::push_resume`],
/// with its effective frame.
#[derive(Debug)]
struct PushedEdit {
    at: Frame,
    kind: EditKind,
    instance: InstanceAddress,
}

/// One thread's scratch for instance calls: one call's inputs and outputs,
/// port-major for its frames, a parameter's modulation per block frame, and
/// what the fault guard's rollback restores.
#[derive(Debug, Default)]
pub(crate) struct Lane {
    call_signals: Vec<f64>,
    call_params: Vec<f64>,
    call_outputs: Vec<f64>,
    /// A source's external rows for the call (ADR 0038 §7).
    call_external: Vec<f64>,
    modulation: Vec<f64>,
    saved_params: Vec<(Base, Option<f64>)>,
    saved: Saved,
}

/// Where a block's records go: the plan's log, or one task's in a parallel
/// segment, and the counters of what did not fit.
#[derive(Debug, Default)]
pub(crate) struct Out {
    log: Vec<LogRecord>,
    log_overflows: u64,
    input_overflows: u64,
    /// Due results of latent modules given up on (`late_result` faults).
    late_results: u64,
    /// Boundary bookkeeping (M2.7-4).
    boundary: BoundaryCounts,
    /// The delivered results that `Delivered` records carry, by their `at`.
    boundary_data: Vec<f32>,
}

/// What a block did at latent modules' boundaries (M2.7-4), beside
/// `late_results`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BoundaryCounts {
    /// Due results delivered (real time).
    pub(crate) delivered: u64,
    /// Delivered results whose data did not fit the block's buffer.
    pub(crate) data_overflows: u64,
    /// Exact replay: staged outcomes applied.
    pub(crate) used: u64,
    /// Exact replay: due frames without a staged outcome.
    pub(crate) unscripted: u64,
    /// Exact replay: recorded deliveries this run could not reproduce.
    pub(crate) unreproduced: u64,
    /// Exact replay (M2.7-8): the earliest (due frame, instance) whose shown
    /// result differs from its recorded hash. Only ever set offline, in a
    /// scripted replay; never in real time.
    pub(crate) hash_mismatch: Option<(Frame, usize)>,
}

impl BoundaryCounts {
    fn add(&mut self, other: BoundaryCounts) {
        self.delivered = self.delivered.saturating_add(other.delivered);
        self.data_overflows = self.data_overflows.saturating_add(other.data_overflows);
        self.used = self.used.saturating_add(other.used);
        self.unscripted = self.unscripted.saturating_add(other.unscripted);
        self.unreproduced = self.unreproduced.saturating_add(other.unreproduced);
        self.hash_mismatch = first_of(self.hash_mismatch, other.hash_mismatch);
    }
}

/// The earlier of two (frame, instance) mismatches, either possibly absent.
/// Not `Option::min`, for which `None` is the least.
fn first_of(a: Option<(Frame, usize)>, b: Option<(Frame, usize)>) -> Option<(Frame, usize)> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

impl Out {
    /// Empties the log and the counters; allocates nothing.
    pub(crate) fn clear(&mut self) {
        self.log.clear();
        self.log_overflows = 0;
        self.input_overflows = 0;
        self.late_results = 0;
        self.boundary = BoundaryCounts::default();
        self.boundary_data.clear();
    }
}

/// An instantiated [`ExecutionPlan`], run in blocks of frames (ADR 0016,
/// ADR 0019 §1).
///
/// Instances, ports and parameters live in flat buffers sized at construction.
/// Each frame runs external input (a plan swap, edits, then external events),
/// emit, process in schedule order and absorb; a block runs the same frames
/// unit by unit, with the same result. See [`Engine::run_block`].
#[derive(Debug)]
pub struct Engine {
    config: EngineConfig,
    fade_len: u64,
    next_frame: Frame,
    /// 0 for the plan of [`Engine::new`], plus one per committed swap.
    version: u64,
    /// Unique in the process, set in [`Engine::new`].
    id: u64,
    plan: PlanState,

    /// The constructor's external list, sorted by (frame, sequence).
    upfront: Vec<ExternalEvent>,
    upfront_next: usize,
    /// Pushed external events in effective-frame order; the first
    /// `queue_consumed` were staged and wait for [`Engine::reclaim_externals`].
    queue: VecDeque<Queued>,
    queue_consumed: usize,
    last_pushed_at: Frame,
    push_ordinal: u64,
    /// The current block's external events, sorted by (target, frame,
    /// sequence).
    staged: Vec<Staged>,

    scheduled: Vec<ScheduledEdit>,
    scheduled_next: usize,
    pushed_edits: VecDeque<PushedEdit>,
    edits_consumed: usize,
    last_pushed_edit_at: Frame,
    /// Exact replay (M2.7-4): pushed boundary outcomes in frame order; the
    /// first `boundaries_consumed` were staged.
    boundaries: VecDeque<PushedBoundary>,
    boundaries_consumed: usize,
    /// The current block's pushed outcomes, sorted by (instance, frame).
    staged_boundaries: Vec<StagedBoundary>,
    /// Boundary bookkeeping since the start.
    boundary: BoundaryCounts,
    /// Exact replay: pushed outcomes that applied to no due frame.
    boundary_unused: u64,

    /// (version, plan version) of a swap committed for the next frame.
    swap_record: Option<(u64, u64)>,
    discards: InputDiscards,
    log_overflows: u64,
    input_overflows: u64,
    /// Due results of latent modules given up on (ADR 0019 §3).
    late_results: u64,

    /// The first frame of the current (or last) block, and its length.
    block_start: Frame,
    block_frames: usize,

    /// The worker threads (none for one thread), kept across swaps.
    pool: Option<Pool>,
    /// The parallel segments run, which is also each one's job epoch.
    parallel_segments: u64,
    /// The test hook (`set_task_hook`).
    #[cfg(feature = "test-hooks")]
    hook: Option<fn(HookPoint)>,
    /// Why the engine stopped (`docs/semantics.md` §14): it runs no frame
    /// after.
    failure: Option<EngineFailure>,
    /// Why the `semaphore` policy's waiter could not be made (it parks).
    waiter_error: Option<String>,
    /// Real time: the hang probe its calls record themselves in (M2.7-9).
    hang: Option<Arc<HangProbe>>,
}

/// How an engine schedules its blocks (`Engine::schedule_stats`).
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScheduleStats {
    /// The threads a block may run on, the calling thread included.
    pub threads: usize,
    /// The worker threads running.
    pub workers: usize,
    /// The running plan's units.
    pub units: usize,
    /// The running plan's tasks.
    pub tasks: usize,
    /// The threads the running plan may use, the calling thread included:
    /// its worker budget under `Schedule::plan_budget` (M2.10-5), else every
    /// thread; never more than the workers running, plus one.
    pub worker_budget: usize,
    /// The running plan's estimated cost per frame, in ns (rounded): what a
    /// segment's frames multiply against `Schedule::parallel_min_ns`.
    pub estimate_ns: u64,
    /// Segments run on the workers.
    pub parallel_segments: u64,
    /// Tasks the workers ran (not the calling thread).
    pub worker_tasks: u64,
    /// Tasks that failed (something unwound outside a primitive's call), on
    /// any lane; each stopped the engine (`docs/semantics.md` §14).
    pub task_failures: u64,
    /// The wake policy.
    pub policy: RtPolicy,
    /// What idle workers block on: `"park"`, or `"semaphore"` (the policy's
    /// waiter); `"none"` without workers.
    pub waiter: &'static str,
}

/// Test hooks only: a broken invariant for [`Engine::inject`] to arm, found
/// by the next blocks as a defect would be (`docs/semantics.md` §14).
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Injection {
    /// Every view of this instance is refused (on the calling thread alone,
    /// its parts are not found).
    RefuseView(InstanceAddress),
    /// Every read of this instance's rows by another task is refused.
    RefuseRead(InstanceAddress),
    /// The next push of a ready task finds no slot.
    DropReady,
    /// The next claim of a task finds its slot empty.
    MissingSlot,
}

/// What a block call's gather changes besides parameter bases, saved so that
/// a fault mid-call can undo the frames after it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Saved {
    log_len: usize,
    log_overflows: u64,
    input_overflows: u64,
    discards: u64,
    suspension_discards: u64,
}

impl Engine {
    /// Instantiates `plan`: creates every primitive through `registry`, prepares
    /// it with the sample rate, the block capacity and
    /// `RngStream::derive(seed, address)` (or, under a scope root, from the
    /// instance's stream key, ADR 0035 §4), and allocates every buffer the
    /// blocks need.
    ///
    /// `external` is the caller's frame-stamped event list, a convenience beside
    /// [`push_external`](Engine::push_external). The plan's schedule is checked,
    /// not trusted: any order that runs each direct source before its receivers
    /// is accepted (ADR 0016 §1), so a test may supply another one.
    pub fn new(
        plan: &ExecutionPlan,
        registry: &Registry,
        config: EngineConfig,
        external: Vec<ExternalEvent>,
    ) -> Result<Engine, EngineError> {
        Engine::with_waiter(plan, registry, config, external, None)
    }

    /// [`new`](Engine::new), with `make` making the workers' [`Waiter`]
    /// (`crate::Waiter`) when the schedule's policy is `semaphore`. Without
    /// it, or if it fails ([`waiter_error`](Engine::waiter_error)), the
    /// workers park.
    pub fn with_waiter(
        plan: &ExecutionPlan,
        registry: &Registry,
        config: EngineConfig,
        external: Vec<ExternalEvent>,
        make: Option<MakeWaiter>,
    ) -> Result<Engine, EngineError> {
        if config.sample_rate == 0 {
            return Err(EngineError::InvalidSampleRate);
        }
        if config.block_capacity == 0 {
            return Err(EngineError::InvalidBlockCapacity);
        }
        // Auto: the performance cores, read once per process.
        let threads = match config.threads {
            0 => performance_cores().0,
            n => n,
        }
        .clamp(1, MAX_THREADS);
        let config = EngineConfig { threads, ..config };
        let (state, _) = PlanState::build(plan, registry, config, &external, None, 0)?;

        // External events: checked against the plan, unique sequence numbers.
        let mut sequences = BTreeSet::new();
        for event in &external {
            let Some((_, role)) = state.role_of(&event.target) else {
                return Err(EngineError::UnknownTarget {
                    target: event.target.clone(),
                });
            };
            if !matches!(role, Role::EventIn(_) | Role::Param(_)) {
                return Err(EngineError::NotAnEventTarget {
                    target: event.target.clone(),
                });
            }
            if !finite(event.payload) {
                return Err(EngineError::NonFiniteValue {
                    sequence: event.sequence,
                });
            }
            if !sequences.insert(event.sequence) {
                return Err(EngineError::DuplicateSequence {
                    sequence: event.sequence,
                });
            }
        }
        let mut upfront = external;
        upfront.sort_by_key(|e| (e.frame, e.sequence));
        // The most up-front events of any K consecutive frames, all targets
        // in total: what one block stages.
        let frames: Vec<u64> = upfront.iter().map(|e| e.frame.0).collect();
        let most_per_block = most_within(&frames, config.block_capacity as u64);

        let workers = threads - 1;
        let (waiter, waiter_error) = match make {
            Some(make) if workers > 0 && config.schedule.policy == RtPolicy::Semaphore => {
                match make(workers) {
                    Ok(waiter) => (Some(waiter), None),
                    Err(error) => (None, Some(error)),
                }
            }
            _ => (None, None),
        };
        Ok(Engine {
            config,
            fade_len: fade_frames(config.sample_rate),
            next_frame: Frame::ZERO,
            version: 0,
            id: NEXT_ENGINE_ID.fetch_add(1, Ordering::Relaxed),
            plan: state,
            upfront,
            upfront_next: 0,
            queue: VecDeque::with_capacity(config.queue_capacity),
            queue_consumed: 0,
            last_pushed_at: Frame::ZERO,
            push_ordinal: 0,
            staged: Vec::with_capacity(most_per_block + config.queue_capacity),
            scheduled: Vec::new(),
            scheduled_next: 0,
            pushed_edits: VecDeque::with_capacity(config.queue_capacity),
            edits_consumed: 0,
            boundaries: VecDeque::with_capacity(config.queue_capacity),
            boundaries_consumed: 0,
            staged_boundaries: Vec::with_capacity(config.queue_capacity),
            boundary: BoundaryCounts::default(),
            boundary_unused: 0,
            last_pushed_edit_at: Frame::ZERO,
            swap_record: None,
            discards: InputDiscards::default(),
            log_overflows: 0,
            input_overflows: 0,
            late_results: 0,
            block_start: Frame::ZERO,
            block_frames: 0,
            // With the wake-up trace on and no workers, a pool of none keeps
            // the trace (the slowest task of each callback); it never runs a
            // parallel segment (`parallel`) and spawns no thread.
            pool: (workers > 0 || config.schedule.trace)
                .then(|| Pool::new(workers, &config.schedule, waiter)),
            parallel_segments: 0,
            #[cfg(feature = "test-hooks")]
            hook: None,
            failure: None,
            waiter_error,
            hang: None,
        })
    }

    /// Suspends `instance` from `frame` on (ADR 0016 §1a): its time stops until a
    /// [`resume`](Engine::resume). Call it before the frame runs; it may allocate.
    pub fn suspend(&mut self, instance: &InstanceAddress, frame: Frame) -> Result<(), EngineError> {
        self.schedule_edit(instance, frame, EditKind::Suspend)
    }

    /// Resumes a suspended `instance` from `frame` on (ADR 0016 §1a). The frame
    /// must come after its suspend. Call it before the frame runs; it may allocate.
    pub fn resume(&mut self, instance: &InstanceAddress, frame: Frame) -> Result<(), EngineError> {
        self.schedule_edit(instance, frame, EditKind::Resume)
    }

    fn schedule_edit(
        &mut self,
        instance: &InstanceAddress,
        frame: Frame,
        kind: EditKind,
    ) -> Result<(), EngineError> {
        let &i =
            self.plan
                .instance_ids
                .get(instance)
                .ok_or_else(|| EngineError::UnknownInstance {
                    instance: instance.clone(),
                })?;
        if frame < self.next_frame {
            return Err(EngineError::FrameInPast {
                frame,
                next: self.next_frame,
            });
        }
        let last = self.plan.last_edit.get(i).copied().flatten();
        let suspended = matches!(last, Some((EditKind::Suspend, _)));
        let alternates = match kind {
            EditKind::Suspend => !suspended,
            EditKind::Resume => suspended,
        };
        if !alternates || !last.is_none_or(|(_, previous)| frame > previous) {
            return Err(EngineError::InvalidEdit {
                instance: instance.clone(),
                frame,
            });
        }
        if let Some(last) = self.plan.last_edit.get_mut(i) {
            *last = Some((kind, frame));
        }
        let pending = self.scheduled.get(self.scheduled_next..).unwrap_or(&[]);
        let at = self.scheduled_next + pending.partition_point(|e| e.frame <= frame);
        self.scheduled.insert(
            at,
            ScheduledEdit {
                frame,
                kind,
                instance: instance.clone(),
            },
        );
        Ok(())
    }

    /// Queues an external event; allocates nothing. Its effective frame is
    /// `max(event.frame, the effective frame of the previous push)`: events
    /// arrive in frame order, and one stamped for a frame that has already run
    /// is applied on the next frame, which its log records name (§12). Its
    /// target is resolved when it is staged, against the plan running then;
    /// an unknown target or a non-finite value is counted in
    /// [`input_discards`](Engine::input_discards), not logged. Sequence numbers
    /// must be unique across the up-front list and pushed events.
    ///
    /// A full queue hands the event back. Used events stay in the queue until
    /// [`reclaim_externals`](Engine::reclaim_externals).
    pub fn push_external(&mut self, event: ExternalEvent) -> Result<(), ExternalFull> {
        if self.queue.len() >= self.config.queue_capacity {
            return Err(ExternalFull(event));
        }
        let at = event.frame.max(self.last_pushed_at);
        self.last_pushed_at = at;
        self.push_ordinal = self.push_ordinal.saturating_add(1);
        self.queue.push_back(Queued {
            at,
            ordinal: self.push_ordinal,
            event,
        });
        Ok(())
    }

    /// Queues a suspend of `instance` (ADR 0016 §1a); allocates nothing. Its
    /// effective frame is the latest of `frame`, the next frame and the previous
    /// pushed edit's. The instance is resolved when the edit applies; an edit
    /// that names no instance of the plan then, or does not fit its state, is
    /// counted in [`input_discards`](Engine::input_discards).
    pub fn push_suspend(
        &mut self,
        instance: InstanceAddress,
        frame: Frame,
    ) -> Result<(), EditFull> {
        self.push_edit(instance, frame, EditKind::Suspend)
    }

    /// Queues a resume of `instance`; see [`push_suspend`](Engine::push_suspend).
    pub fn push_resume(&mut self, instance: InstanceAddress, frame: Frame) -> Result<(), EditFull> {
        self.push_edit(instance, frame, EditKind::Resume)
    }

    fn push_edit(
        &mut self,
        instance: InstanceAddress,
        frame: Frame,
        kind: EditKind,
    ) -> Result<(), EditFull> {
        if self.pushed_edits.len() >= self.config.queue_capacity {
            return Err(EditFull(instance));
        }
        let at = frame.max(self.next_frame).max(self.last_pushed_edit_at);
        self.last_pushed_edit_at = at;
        self.pushed_edits
            .push_back(PushedEdit { at, kind, instance });
        Ok(())
    }

    /// Takes back the pushed external events that have been used, freeing their
    /// queue space. Drop them off the real-time thread.
    pub fn reclaim_externals(&mut self) -> impl Iterator<Item = ExternalEvent> + '_ {
        let used = mem::take(&mut self.queue_consumed);
        self.queue.drain(..used).map(|queued| queued.event)
    }

    /// Takes back the addresses of pushed edits that have been applied (or
    /// discarded), freeing their queue space. Drop them off the real-time thread.
    pub fn reclaim_edits(&mut self) -> impl Iterator<Item = InstanceAddress> + '_ {
        let used = mem::take(&mut self.edits_consumed);
        self.pushed_edits.drain(..used).map(|edit| edit.instance)
    }

    /// Exact replay (M2.7-4, offline, with
    /// [`scripted_boundaries`](EngineConfig::scripted_boundaries)): queues the
    /// recorded outcome of `instance`'s due block at `frame`. Push them in
    /// frame order, before the block that holds their frame runs. The
    /// instance is resolved against the plan running then; an outcome that
    /// meets no due frame is counted in
    /// [`boundary_mismatches`](Engine::boundary_mismatches). A full queue
    /// hands the outcome back.
    pub fn push_boundary(
        &mut self,
        instance: InstanceAddress,
        frame: Frame,
        outcome: Scripted,
    ) -> Result<(), Scripted> {
        if self.boundaries.len() >= self.config.queue_capacity {
            return Err(outcome);
        }
        self.boundaries.push_back(PushedBoundary {
            at: frame,
            instance,
            outcome,
        });
        Ok(())
    }

    /// Drops the pushed boundary outcomes that have been staged, freeing
    /// their queue space (offline only).
    pub fn reclaim_boundaries(&mut self) {
        let used = mem::take(&mut self.boundaries_consumed);
        self.boundaries.drain(..used);
    }

    /// The pushed boundary outcomes of the block of `frames` frames from
    /// `start`, resolved to instances and sorted by (instance, frame).
    fn stage_boundaries(&mut self, start: Frame, frames: usize) {
        self.staged_boundaries.clear();
        let end = start.0.saturating_add(frames as u64);
        while let Some(pushed) = self.boundaries.get(self.boundaries_consumed) {
            if pushed.at.0 >= end {
                break;
            }
            let entry = self.boundaries_consumed;
            self.boundaries_consumed += 1;
            match self.plan.instance_ids.get(&pushed.instance) {
                Some(&slot) if pushed.at >= start => self.staged_boundaries.push(StagedBoundary {
                    slot,
                    frame: pushed.at,
                    entry,
                }),
                _ => self.boundary_unused = self.boundary_unused.saturating_add(1),
            }
        }
        self.staged_boundaries
            .sort_unstable_by_key(|s| (s.slot, s.frame));
    }

    /// Instantiates `plan` for a swap (ADR 0006); call it off the real-time
    /// thread, it allocates. An instance with the same address, module type and
    /// descriptor as one running now **survives**: [`commit_swap`](Engine::commit_swap)
    /// moves its state in. Every other instance is created and prepared, and its
    /// `audio` outputs fade in from the swap frame. Up-front events and queued
    /// input stay with the engine.
    pub fn prepare_swap(
        &self,
        plan: &ExecutionPlan,
        registry: &Registry,
    ) -> Result<PreparedSwap, EngineError> {
        prepare_swap(
            &self.plan,
            SwapTarget {
                engine: self.id,
                version: self.version,
                config: self.config,
            },
            &self.upfront,
            plan,
            registry,
        )
    }

    /// The identity a swap must name to commit here, and the configuration
    /// it must be built with.
    pub(crate) fn swap_target(&self) -> SwapTarget {
        SwapTarget {
            engine: self.id,
            version: self.version,
            config: self.config,
        }
    }

    /// Swaps in a prepared plan between frames, effective from `frame`, which
    /// must be [`next_frame`](Engine::next_frame). Allocates nothing: it moves
    /// each survivor's state (O(instances + ports)), sets each held modulation,
    /// then exchanges the plans, so `swap` holds the old one afterwards. The
    /// version goes up by one and the frame's log starts with a swap record.
    ///
    /// Refused, before any state moves, when `swap` was prepared by another
    /// engine, when `frame` is not the next frame, when `swap` was prepared at
    /// another version or is already committed, when a swap is already
    /// committed for this frame, when the last frame's log has not been
    /// drained (its records name the old plan's ports), and, in an exact
    /// replay, when a hash mismatch has not been taken
    /// ([`take_boundary_hash_mismatch`](Engine::take_boundary_hash_mismatch):
    /// it names an instance of the old plan).
    pub fn commit_swap(
        &mut self,
        swap: &mut PreparedSwap,
        frame: Frame,
    ) -> Result<(), EngineError> {
        if swap.engine != self.id {
            return Err(EngineError::ForeignSwap);
        }
        if frame != self.next_frame {
            return Err(EngineError::SwapFrame {
                frame,
                next: self.next_frame,
            });
        }
        if swap.committed || swap.from_version != self.version {
            return Err(EngineError::StaleSwap);
        }
        if self.swap_record.is_some() {
            return Err(EngineError::SwapPending);
        }
        if !self.plan.out.log.is_empty() {
            return Err(EngineError::LogNotDrained);
        }
        // A plain field test: set only by an offline exact replay, never in
        // real time.
        if self.boundary.hash_mismatch.is_some() {
            return Err(EngineError::MismatchNotTaken);
        }
        let (new, old) = (&mut swap.plan, &mut self.plan);
        for &(n, o) in &swap.survivors {
            move_instance(new, old, n, o);
        }
        for &(n, o) in &new.kept_groups {
            if let (Some(to), Some(from)) = (new.group_states.get(n), old.group_states.get(o)) {
                let asleep = from.asleep.load(Ordering::Relaxed);
                to.asleep.store(asleep, Ordering::Relaxed);
                to.quiet
                    .store(from.quiet.load(Ordering::Relaxed), Ordering::Relaxed);
            }
        }
        let new_params = new.cells.params.get_mut();
        let old_params = old.cells.params.get();
        for hold in &swap.holds {
            let held = if hold.removed.is_empty() {
                old_params
                    .get(hold.old_param)
                    .and_then(|p| p.held_modulation)
            } else {
                let removed = swap
                    .removed_sources
                    .get(hold.removed.clone())
                    .unwrap_or(&[]);
                Some(sum(removed, &old.outputs))
            };
            if let Some(param) = new_params.get_mut(hold.param) {
                param.held_modulation = held;
            }
        }
        mem::swap(&mut self.plan, &mut swap.plan);
        swap.committed = true;
        self.version = self.version.saturating_add(1);
        self.swap_record = Some((self.version, swap.plan_version));
        Ok(())
    }

    /// The frame to swap out an instance suspended at `suspend`: its `audio`
    /// outputs are exactly 0 from there on (`suspend` + *F*).
    pub fn removal_swap_frame(&self, suspend: Frame) -> Frame {
        Frame(suspend.0.saturating_add(self.fade_len))
    }

    /// The plan version: 0 for the plan of [`new`](Engine::new), plus one per
    /// committed swap.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Runs the next frame: [`run_block(1)`](Engine::run_block).
    pub fn run_frame(&mut self) {
        self.run_block(1);
    }

    /// Runs the next `frames` frames, at most the block capacity, and returns
    /// how many ran. The outputs and the log are bit-identical to running
    /// those frames one at a time, each in the four phases of ADR 0016 §2:
    /// 1. external input: a swap committed for the frame (its record), the
    ///    edits effective at it, then the external events effective at it
    ///    become inputs;
    /// 2. emit: every state-output instance writes its outputs from state;
    /// 3. process: direct instances in schedule order, each after its events
    ///    and parameters for the frame are applied;
    /// 4. absorb: every state-output instance takes its inputs, events and
    ///    parameters for the frame.
    ///
    /// The block runs the plan's units in order (ADR 0019 §1,
    /// `docs/semantics.md` §13): an acyclic direct instance in one `process`
    /// call, a state-output instance and every cycle one frame at a time. It
    /// is split where an edit takes effect; external events are delivered at
    /// their frames inside it. A swap is committed only between blocks, so
    /// callers split at swap frames.
    ///
    /// Allocates nothing. The block's records are in
    /// [`frame_log`](Engine::frame_log) until the next call, or until
    /// [`drain_log`](Engine::drain_log).
    ///
    /// A failure of the engine itself (`docs/semantics.md` §14) stops it: the
    /// call returns 0, the block's frames and log are not to be used, and
    /// [`failure`](Engine::failure) says why; every later call returns 0.
    pub fn run_block(&mut self, frames: usize) -> usize {
        let k = frames.min(self.plan.capacity);
        if k == 0 || self.failure.is_some() {
            return 0;
        }
        let start = self.next_frame;
        self.block_start = start;
        self.block_frames = k;
        self.plan.out.log.clear();
        if let Some((version, plan_version)) = self.swap_record.take() {
            let record = LogRecord::Swap {
                frame: start,
                version,
                plan_version,
            };
            push_record(&mut self.plan.out.log, &mut self.log_overflows, record);
        }

        self.stage_externals(start, k);
        if self.config.scripted_boundaries {
            self.stage_boundaries(start, k);
        }
        let used_before = self.boundary.used;
        for events in self.plan.cells.emitted.get_mut() {
            events.clear();
        }
        // Segments: an edit takes effect only at a segment's first frame.
        let mut a = 0;
        while a < k {
            let frame = Frame(start.0.saturating_add(a as u64));
            self.apply_edits(frame);
            let b = self
                .next_edit_after(frame)
                .and_then(|next| usize::try_from(next.0.saturating_sub(start.0)).ok())
                .map_or(k, |b| b.clamp(a + 1, k));
            if let Some(reason) = self.run_segment(a, b) {
                self.failure = Some(EngineFailure { frame, reason });
                self.plan.out.log.clear();
                return 0;
            }
            self.refresh_last(b - 1);
            a = b;
        }

        // The sources' rows were read: the next block's start at 0 (a
        // driver that writes none gives 0, never this block's again).
        self.plan.external.fill(0.0);
        let used = self.boundary.used.saturating_sub(used_before);
        let unused = (self.staged_boundaries.len() as u64).saturating_sub(used);
        self.boundary_unused = self.boundary_unused.saturating_add(unused);
        self.next_frame = Frame(start.0.saturating_add(k as u64));
        k
    }

    /// The earliest frame after [`next_frame`](Engine::next_frame) at which
    /// queued input takes effect: a pushed event, a pushed edit or a
    /// scheduled edit. The real-time runner splits its blocks there.
    /// Allocates nothing.
    pub fn next_command_frame(&self) -> Option<Frame> {
        let next = self.next_frame;
        let event = self
            .queue
            .get(self.queue.partition_point(|q| q.at <= next))
            .map(|q| q.at);
        let edit = self
            .pushed_edits
            .get(self.pushed_edits.partition_point(|e| e.at <= next))
            .map(|e| e.at);
        let pending = self.scheduled.get(self.scheduled_next..).unwrap_or(&[]);
        let scheduled = pending
            .get(pending.partition_point(|e| e.frame <= next))
            .map(|e| e.frame);
        [event, edit, scheduled].into_iter().flatten().min()
    }

    /// The frame of the next edit after `frame`, once the edits of `frame`
    /// are applied: where the block is split.
    fn next_edit_after(&self, frame: Frame) -> Option<Frame> {
        let scheduled = self.scheduled.get(self.scheduled_next).map(|e| e.frame);
        let pushed = self.pushed_edits.get(self.edits_consumed).map(|e| e.at);
        [scheduled, pushed]
            .into_iter()
            .flatten()
            .filter(|&f| f > frame)
            .min()
    }

    /// Edits come first in a frame (ADR 0016 §3): the scheduled ones, then the
    /// pushed ones, each resolved against the plan running now.
    fn apply_edits(&mut self, frame: Frame) {
        while let Some(edit) = self.scheduled.get(self.scheduled_next) {
            if edit.frame > frame {
                break;
            }
            self.scheduled_next += 1;
            self.plan.apply_edit(
                &mut self.discards,
                &mut self.log_overflows,
                &edit.instance,
                edit.kind,
                frame,
                false,
            );
        }
        while let Some(edit) = self.pushed_edits.get(self.edits_consumed) {
            if edit.at > frame {
                break;
            }
            self.edits_consumed += 1;
            self.plan.apply_edit(
                &mut self.discards,
                &mut self.log_overflows,
                &edit.instance,
                edit.kind,
                frame,
                true,
            );
        }
    }

    /// The external events effective in the block of `frames` frames from
    /// `start`, up-front then pushed, resolved against the running plan, each
    /// at its effective frame (a late one at the block's first frame), sorted
    /// by (target, frame, sequence).
    fn stage_externals(&mut self, start: Frame, frames: usize) {
        self.staged.clear();
        let end = start.0.saturating_add(frames as u64);
        let index = |at: Frame| usize::try_from(at.0.saturating_sub(start.0)).unwrap_or(0);
        while let Some(event) = self.upfront.get(self.upfront_next) {
            if event.frame.0 >= end {
                break;
            }
            self.upfront_next += 1;
            let ordinal = self.upfront_next as u64;
            let item = resolve(
                &self.plan,
                &mut self.discards,
                event,
                index(event.frame),
                false,
                ordinal,
            );
            push_staged(&mut self.staged, &mut self.input_overflows, item);
        }
        while let Some(queued) = self.queue.get(self.queue_consumed) {
            if queued.at.0 >= end {
                break;
            }
            self.queue_consumed += 1;
            let item = resolve(
                &self.plan,
                &mut self.discards,
                &queued.event,
                index(queued.at),
                true,
                queued.ordinal,
            );
            push_staged(&mut self.staged, &mut self.input_overflows, item);
        }
        self.staged
            .sort_unstable_by_key(|s| (s.target, s.frame, s.sequence, s.pushed, s.ordinal));
    }

    /// The workers the running plan may use: every worker, or under
    /// `Schedule::plan_budget` its worker budget less the calling thread
    /// (M2.10-5). Timing only.
    fn eligible(&self) -> usize {
        let workers = self.pool.as_ref().map_or(0, Pool::workers);
        if self.config.schedule.plan_budget {
            workers.min(self.plan.tasks.budget.saturating_sub(1))
        } else {
            workers
        }
    }

    /// Whether a segment of `frames` frames runs on the workers: the plan
    /// may use a worker (`eligible`) and has two tasks or more, the segment
    /// is long and costly enough (`Schedule`), and every task's log has room
    /// for its staged external events. Otherwise the calling thread runs it
    /// alone, with the same result.
    fn parallel(&mut self, frames: usize) -> bool {
        let schedule = self.config.schedule;
        let eligible = self.eligible();
        let plan = &mut self.plan;
        if eligible == 0
            || plan.tasks.len() < 2
            || frames < schedule.min_frames
            || plan.tasks.estimate_ns * (frames as f64) < (schedule.parallel_min_ns as f64)
        {
            return false;
        }
        let spare = task_spare(plan.capacity);
        let tasks = &mut plan.tasks;
        tasks.staged.fill(0);
        for staged in &self.staged {
            let Some(&Some((i, _))) = plan.roles.get(staged.target) else {
                continue;
            };
            let t = tasks.instance_task.get(i).copied().unwrap_or(0) as usize;
            if let Some(count) = tasks.staged.get_mut(t) {
                *count += 1;
                if *count > spare {
                    return false;
                }
            }
        }
        true
    }

    /// Frames `a..b` of the block, unit by unit: on the calling thread, or
    /// as tasks on the workers too (ADR 0019 §2). Either way each unit writes
    /// only its own instances' rows and reads its sources' in canonical
    /// order, and the tasks' logs are joined in task order, which is unit
    /// order: the result is the same bit for bit. Returns why the engine
    /// failed in it, if it did (`docs/semantics.md` §14): a task unwound
    /// outside a primitive's call, or an access was refused.
    ///
    /// An exact replay's hash mismatch found before such a failure is kept
    /// (M2.7-8): it is the replay's first cause, whatever failed after it.
    /// The failure exits return before the segment's counters are merged,
    /// so it is taken from the outs here. Allocates nothing; only an offline
    /// exact replay ever sets one.
    fn run_segment(&mut self, a: usize, b: usize) -> Option<FailureReason> {
        let failure = self.run_segment_units(a, b);
        if failure.is_some() {
            let plan = &mut self.plan;
            let mut found = plan.out.boundary.hash_mismatch.take();
            for out in plan.cells.outs.get_mut() {
                found = first_of(found, out.boundary.hash_mismatch.take());
            }
            self.boundary.hash_mismatch = first_of(self.boundary.hash_mismatch, found);
        }
        failure
    }

    /// [`run_segment`](Engine::run_segment) without keeping a mismatch on a
    /// failure.
    fn run_segment_units(&mut self, a: usize, b: usize) -> Option<FailureReason> {
        let parallel = self.parallel(b - a);
        let eligible = self.eligible();
        let trace = self.config.schedule.trace;
        let plan = &mut self.plan;
        let fx = Fixed {
            units: &plan.units,
            groups: &plan.groups,
            group_states: &plan.group_states,
            boundary: &plan.boundary,
            external: &plan.external,
            capacity: plan.capacity,
            signal_sources: &plan.signal_sources,
            event_inputs: &plan.event_inputs,
            outputs: &plan.outputs,
            param_values: &plan.param_values,
            output_audio: &plan.output_audio,
            output_ports: &plan.output_ports,
            sink_ports: &plan.sink_ports,
            staged: &self.staged,
            start: self.block_start,
            fade_len: self.fade_len,
            wait: !self.config.realtime,
            hang: self.hang.as_deref(),
            record_data: self.config.realtime && self.config.record_boundary_data,
            script: (self.config.scripted_boundaries && !self.config.realtime)
                .then_some((&self.staged_boundaries[..], &self.boundaries)),
            a,
            b,
        };
        match self.pool.as_mut() {
            Some(pool) if parallel => {
                self.parallel_segments += 1;
                let tasks = &plan.tasks;
                let body = |access: &mut Access<'_>, t: usize| {
                    for u in tasks.units(t) {
                        run_unit(&fx, access, u);
                    }
                };
                let (mut dispatch, stats) = pool.split();
                let job = Job::new(&mut plan.cells, self.parallel_segments, &body, stats);
                #[cfg(feature = "test-hooks")]
                let job = job.with_hook(self.hook);
                // The job holds the cells until it is run: no worker is in it
                // once `run` returns.
                dispatch.run(&job, eligible);
                if let Some(reason) = job.failure() {
                    return Some(reason);
                }
                if plan.cells.take_refusals() > 0 {
                    return Some(FailureReason::InvariantViolation);
                }
                let main = &mut plan.out;
                for out in plan.cells.outs.get_mut() {
                    main.log_overflows = main.log_overflows.saturating_add(out.log_overflows);
                    main.input_overflows = main.input_overflows.saturating_add(out.input_overflows);
                    main.late_results = main.late_results.saturating_add(out.late_results);
                    main.boundary.add(out.boundary);
                    out.boundary = BoundaryCounts::default();
                    let (base, words) = (main.boundary_data.len(), out.boundary_data.len());
                    let fits = base + words <= main.boundary_data.capacity();
                    if fits {
                        main.boundary_data.extend_from_slice(&out.boundary_data);
                    }
                    out.boundary_data.clear();
                    for record in out.log.drain(..) {
                        let record = match record {
                            LogRecord::Delivered {
                                frame,
                                instance,
                                at,
                                words,
                                lost,
                                fnv1a64,
                            } if words > 0 => {
                                let lost = lost || !fits;
                                if !fits {
                                    main.boundary.data_overflows =
                                        main.boundary.data_overflows.saturating_add(1);
                                }
                                LogRecord::Delivered {
                                    frame,
                                    instance,
                                    at: if lost { 0 } else { at + base as u32 },
                                    words: if lost { 0 } else { words },
                                    lost,
                                    fnv1a64,
                                }
                            }
                            record => record,
                        };
                        push_record(&mut main.log, &mut main.log_overflows, record);
                    }
                }
            }
            pool => {
                #[cfg(feature = "test-hooks")]
                let refuse_view = plan.cells.refused_view();
                let c = &mut plan.cells;
                if let Some(lane) = c.lanes.get_mut().first_mut() {
                    let mut whole = Whole {
                        k: plan.capacity,
                        slots: c.slots.get_mut(),
                        primitives: c.primitives.get_mut(),
                        params: c.params.get_mut(),
                        outputs: c.outputs.get_mut(),
                        held: c.held.get_mut(),
                        signal_in: c.signal_in.get_mut(),
                        param_rows: c.param_rows.get_mut(),
                        sinks: c.sinks.get_mut(),
                        emitted: c.emitted.get_mut(),
                        lane,
                        out: &mut plan.out,
                        refused: false,
                        #[cfg(feature = "test-hooks")]
                        refuse_view,
                    };
                    let pool = pool.as_deref();
                    // Anything that unwinds here is outside a primitive's
                    // call (those are caught at the call): the engine fails.
                    let ran = caught(|| {
                        match pool.filter(|_| trace) {
                            // The wake-up trace (M2.7-1): the same units in the
                            // same order, task by task (tasks are contiguous runs
                            // of the unit order), each task's body timed, so a
                            // segment on the calling thread has its slowest task
                            // too.
                            Some(pool) => {
                                let tasks = &plan.tasks;
                                let mut slowest = 0u64;
                                for t in 0..tasks.len() {
                                    let began = Instant::now();
                                    for u in tasks.units(t) {
                                        whole_unit(&fx, &mut whole, u);
                                    }
                                    let body = u64::try_from(began.elapsed().as_nanos())
                                        .unwrap_or(u64::MAX);
                                    slowest = slowest.max(body.max(1));
                                }
                                pool.stats()
                                    .slowest_task_ns
                                    .fetch_max(slowest, Ordering::Relaxed);
                            }
                            None => {
                                for u in 0..fx.units.order.len() {
                                    whole_unit(&fx, &mut whole, u);
                                }
                            }
                        }
                    });
                    if !ran {
                        return Some(FailureReason::TaskPanic);
                    }
                    if whole.refused {
                        return Some(FailureReason::InvariantViolation);
                    }
                }
            }
        }
        let out = &mut self.plan.out;
        self.log_overflows = self
            .log_overflows
            .saturating_add(mem::take(&mut out.log_overflows));
        self.input_overflows = self
            .input_overflows
            .saturating_add(mem::take(&mut out.input_overflows));
        self.late_results = self
            .late_results
            .saturating_add(mem::take(&mut out.late_results));
        self.boundary.add(mem::take(&mut out.boundary));
        None
    }

    /// The last frame's values: block frame `f`'s outputs, signal inputs and
    /// effective parameter values, what edits, swaps and the accessors read.
    fn refresh_last(&mut self, f: usize) {
        let plan = &mut self.plan;
        let k = plan.capacity;
        let rows = [
            (&mut plan.outputs, plan.cells.outputs.get()),
            (&mut plan.signal_in, plan.cells.signal_in.get()),
            (&mut plan.param_values, plan.cells.param_rows.get()),
        ];
        for (last, block) in rows {
            for (o, last) in last.iter_mut().enumerate() {
                if let Some(&value) = block.get(o * k + f) {
                    *last = value;
                }
            }
        }
    }

    /// The configuration the engine was built with, `threads` resolved.
    pub fn config(&self) -> EngineConfig {
        self.config
    }

    /// Its worker threads, for a driver to run code on them (ADR 0019 §4).
    pub fn workers(&self) -> Workers {
        match &self.pool {
            Some(pool) if pool.workers() > 0 => pool.handle(self.config.threads),
            _ => Workers::none(self.config.threads),
        }
    }

    /// Calls `hook` when a thread enters and leaves a parallel segment, and
    /// before and after the body of each task it runs (tests: delays,
    /// allocation guards, failures). Tests only (feature `test-hooks`).
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn set_task_hook(&mut self, hook: Option<fn(HookPoint)>) {
        self.hook = hook;
    }

    /// Arms a broken invariant for the next blocks to find, as a defect
    /// would (`docs/semantics.md` §14). Tests only (feature `test-hooks`).
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn inject(&mut self, injection: Injection) {
        let index = |address: &InstanceAddress| {
            self.plan
                .instances
                .iter()
                .position(|a| a == address)
                .unwrap_or(usize::MAX)
        };
        let armed = match injection {
            Injection::RefuseView(address) => Armed::Refuse(Refuse::View(index(&address))),
            Injection::RefuseRead(address) => Armed::Refuse(Refuse::Read(index(&address))),
            Injection::DropReady => Armed::DropReady,
            Injection::MissingSlot => Armed::MissingSlot,
        };
        self.plan.cells.inject(armed);
    }

    /// Why the engine stopped, if it did (`docs/semantics.md` §14): it ran
    /// nothing of that block's frames that anyone may use, and runs no
    /// further frame.
    pub fn failure(&self) -> Option<EngineFailure> {
        self.failure
    }

    /// How the engine schedules its blocks.
    #[doc(hidden)]
    pub fn schedule_stats(&self) -> ScheduleStats {
        let pool = self.pool.as_ref();
        let stats = pool.map(|p| p.stats());
        let count =
            |c: Option<&std::sync::atomic::AtomicU64>| c.map_or(0, |c| c.load(Ordering::Relaxed));
        ScheduleStats {
            threads: self.config.threads,
            workers: pool.map_or(0, Pool::workers),
            units: self.plan.units.order.len(),
            tasks: self.plan.tasks.len(),
            worker_budget: self.eligible() + 1,
            estimate_ns: self.plan.tasks.estimate_ns.round() as u64,
            parallel_segments: self.parallel_segments,
            worker_tasks: count(stats.map(|s| &s.worker_tasks)),
            task_failures: count(stats.map(|s| &s.task_failures)),
            policy: self.config.schedule.policy,
            waiter: match pool {
                None => "none",
                Some(pool) if pool.workers() == 0 => "none",
                Some(pool) if pool.waits_on_waiter() => "semaphore",
                Some(_) => "park",
            },
        }
    }

    /// Why the `semaphore` policy's waiter could not be made, so that the
    /// workers park instead.
    #[doc(hidden)]
    pub fn waiter_error(&self) -> Option<&str> {
        self.waiter_error.as_deref()
    }

    /// Real time: the hang probe its primitive calls record themselves in
    /// (M2.7-9); one slot per thread lane.
    pub(crate) fn set_hang_probe(&mut self, probe: Arc<HangProbe>) {
        self.hang = Some(probe);
    }

    /// A driver's callback of `frames` frames starts (the audio thread;
    /// allocates, locks and blocks nowhere): under `semaphore` and `fanout`
    /// the plan's eligible workers are woken if it can run in parallel in it
    /// (a worker it may use, two tasks or more, and a block of `frames`
    /// reaching the schedule's thresholds), and the wake-up trace starts the
    /// callback. Timing only.
    #[doc(hidden)]
    pub fn begin_callback(&mut self, frames: usize) {
        let eligible = self.eligible();
        let Some(pool) = self.pool.as_ref() else {
            return;
        };
        let schedule = self.config.schedule;
        let k = frames.min(self.config.block_capacity);
        let tasks = &self.plan.tasks;
        let parallel = eligible > 0
            && tasks.len() >= 2
            && k >= schedule.min_frames
            && tasks.estimate_ns * (k as f64) >= schedule.parallel_min_ns as f64;
        pool.begin_callback(parallel, eligible);
    }

    /// The callback ends: the wake-up trace folds it in.
    #[doc(hidden)]
    pub fn end_callback(&mut self) {
        if let Some(pool) = self.pool.as_ref() {
            pool.end_callback();
        }
    }

    /// The wake-up trace (`Schedule::trace`), if kept and there are workers.
    #[doc(hidden)]
    pub fn wake_stats(&self) -> Option<WakeStats> {
        let worker_budget = self.eligible() + 1;
        self.pool
            .as_ref()
            .and_then(Pool::wake_stats)
            .map(|wake| WakeStats {
                worker_budget,
                ..wake
            })
    }

    /// The next frame [`run_frame`](Engine::run_frame) will run.
    pub fn next_frame(&self) -> Frame {
        self.next_frame
    }

    /// The suspension fade length *F* in frames: 5 ms at the sample rate,
    /// rounded half up.
    pub fn fade_frames(&self) -> u64 {
        self.fade_len
    }

    /// What the last block did, in execution order (frame by frame after
    /// [`run_frame`](Engine::run_frame)).
    pub fn frame_log(&self) -> &[LogRecord] {
        &self.plan.out.log
    }

    /// Hands the last block's records to `out` frame by frame, each frame's
    /// in canonical order (that of `log.jsonl`, `docs/semantics.md` §9), and
    /// empties the log; allocates nothing. The log holds one block: drain it
    /// after each [`run_block`](Engine::run_block), and before a
    /// [`commit_swap`](Engine::commit_swap), which refuses an undrained log.
    pub fn drain_log(&mut self, out: &mut impl FnMut(&LogRecord)) {
        self.drain_log_with(&mut |record, _| out(record));
    }

    /// [`drain_log`](Engine::drain_log), handing each record with the
    /// delivered result it carries (a `Delivered` record with `words`, in
    /// real time with
    /// [`record_boundary_data`](EngineConfig::record_boundary_data)); empty
    /// for every other record. Allocates nothing.
    pub fn drain_log_with(&mut self, out: &mut impl FnMut(&LogRecord, &[f32])) {
        let plan = &mut self.plan;
        let log = &plan.out.log;
        plan.log_order.clear();
        plan.log_order.extend(0..log.len());
        plan.log_order
            .sort_unstable_by_key(|&k| (log.get(k).map(|r| (r.frame(), r.order())), k));
        let data = &plan.out.boundary_data;
        for &k in &plan.log_order {
            if let Some(record) = log.get(k) {
                let words = match *record {
                    LogRecord::Delivered { at, words, .. } => {
                        let (at, words) = (at as usize, words as usize);
                        data.get(at..at + words).unwrap_or(&[])
                    }
                    _ => &[],
                };
                out(record, words);
            }
        }
        plan.out.log.clear();
        plan.out.boundary_data.clear();
    }

    /// Log records dropped because the block's log was full. The buffer is
    /// sized so that this stays 0.
    pub fn log_overflows(&self) -> u64 {
        self.log_overflows
    }

    /// Due results of latent modules given up on, since the start: each is a
    /// `late_result` fault in the log (ADR 0019 §3). Always 0 offline, unless
    /// a result was lost.
    pub fn late_results(&self) -> u64 {
        self.late_results
    }

    /// Real time (M2.7-4): due results of latent modules delivered, since
    /// the start; each is a `Delivered` record.
    pub fn delivered_results(&self) -> u64 {
        self.boundary.delivered
    }

    /// Delivered results whose data did not fit the block's buffer (their
    /// records say `lost`). The buffer is sized so that this stays 0.
    pub fn boundary_data_overflows(&self) -> u64 {
        self.boundary.data_overflows
    }

    /// Exact replay (M2.7-4): due frames without a pushed outcome, plus
    /// pushed outcomes that met no due frame. 0 when the recorded outcomes
    /// and this run's due frames agree.
    pub fn boundary_mismatches(&self) -> u64 {
        self.boundary
            .unscripted
            .saturating_add(self.boundary_unused)
    }

    /// Exact replay (M2.7-4): recorded deliveries this run could not
    /// reproduce (the device lost the result, or the module refused the
    /// recorded data).
    pub fn boundary_unreproduced(&self) -> u64 {
        self.boundary.unreproduced
    }

    /// Exact replay (M2.7-8): the earliest due block, since the last call,
    /// whose shown result differs from the hash pushed with its outcome, as
    /// (due frame, instance address); and forgets it. Take it before every
    /// [`commit_swap`](Engine::commit_swap), which refuses while one is
    /// untaken (its instance is one of the plan that ran). Only an offline
    /// exact replay sets it; call it off the real-time thread (it clones the
    /// address). The mismatch is forgotten only once its address is known.
    pub fn take_boundary_hash_mismatch(&mut self) -> Option<(Frame, InstanceAddress)> {
        let (frame, slot) = self.boundary.hash_mismatch?;
        let address = self.instance_address(InstanceId(slot))?.clone();
        self.boundary.hash_mismatch = None;
        Some((frame, address))
    }

    /// The current plan's instances whose type is reproducible on the same
    /// machine only (ADR 0019 §3), in address order: what a manifest records.
    pub fn same_machine(&self) -> Vec<SameMachine> {
        let plan = &self.plan;
        let mut found: Vec<SameMachine> = plan
            .instances
            .iter()
            .zip(&plan.types)
            .filter(|(_, (_, d))| d.reproducibility == Reproducibility::SameMachine)
            .map(|(address, (type_name, d))| SameMachine {
                instance: address.to_string(),
                type_name: (*type_name).to_owned(),
                latency_blocks: d.latency.map(|l| l.latency_blocks),
                block_frames: d.latency.map(|l| l.block_frames),
            })
            .collect();
        found.sort_by(|a, b| a.instance.cmp(&b.instance));
        found
    }

    /// Events dropped, not delivered and not logged, because an instance's
    /// event-input buffer (or an output's block store) was full. The buffers
    /// are sized so that this stays 0.
    pub fn input_overflows(&self) -> u64 {
        self.input_overflows
    }

    /// External events and edits that had no effect and are not in the log.
    pub fn input_discards(&self) -> InputDiscards {
        self.discards
    }

    /// The id of `port` in log records.
    pub fn port_id(&self, port: &PortAddress) -> Option<PortId> {
        self.plan.ports.binary_search(port).ok().map(PortId)
    }

    /// `record` with addresses, as one line of `log.jsonl`. Records name the
    /// ports and instances of the plan that wrote them: convert them before
    /// the next swap.
    pub fn log_line(&self, record: &LogRecord) -> Option<LogLine<'_>> {
        self.plan.line(record)
    }

    fn role(&self, port: &PortAddress) -> Option<Role> {
        Some(self.plan.role_of(port)?.1)
    }

    fn slot(&self, instance: &InstanceAddress) -> Option<&Slot> {
        self.plan
            .cells
            .slots
            .get()
            .get(*self.plan.instance_ids.get(instance)?)
    }

    /// The value readers saw of signal output `port` in the last frame.
    pub fn signal_output(&self, port: &PortAddress) -> Option<f64> {
        match self.role(port)? {
            Role::SignalOut(o) => self.plan.outputs.get(o).copied(),
            _ => None,
        }
    }

    /// The summed value of signal input `port` in the last frame.
    pub fn signal_input(&self, port: &PortAddress) -> Option<f64> {
        match self.role(port)? {
            Role::SignalIn(k) => self.plan.signal_in.get(k).copied(),
            _ => None,
        }
    }

    /// The base and effective value of parameter `port`.
    pub fn parameter(&self, port: &PortAddress) -> Option<ParameterValue> {
        match self.role(port)? {
            Role::Param(j) => self.parameter_at(j),
            _ => None,
        }
    }

    /// The number of parameters of the running plan.
    pub(crate) fn parameter_count(&self) -> usize {
        self.plan.cells.params.len()
    }

    /// The base and effective value of the running plan's parameter `j`, as
    /// [`parameter`](Engine::parameter) gives them. Allocates nothing.
    pub(crate) fn parameter_at(&self, j: usize) -> Option<ParameterValue> {
        Some(ParameterValue {
            base: self.plan.cells.params.get().get(j)?.base.value(),
            effective: self.plan.param_values.get(j).copied()?,
        })
    }

    /// How many events reached `instance` and had no effect: while it was
    /// suspended or muted, or triggers sent to its parameters.
    pub fn discards(&self, instance: &InstanceAddress) -> Option<u64> {
        self.slot(instance).map(|s| s.discards)
    }

    /// Whether `instance` is suspended.
    pub fn is_suspended(&self, instance: &InstanceAddress) -> Option<bool> {
        self.slot(instance).map(|s| s.suspended)
    }

    /// Whether the sleep group whose members are under `members` is asleep
    /// after the last block (ADR 0044 §11); `None` when the running plan
    /// has no such group.
    pub fn is_asleep(&self, members: &InstanceAddress) -> Option<bool> {
        let g = self.plan.groups.iter().position(|g| &g.key.0 == members)?;
        self.plan
            .group_states
            .get(g)
            .map(|s| s.asleep.load(Ordering::Relaxed))
    }

    /// The sleep groups of the running plan, by members address, and
    /// whether each is asleep after the last block (ADR 0044 §11).
    pub fn sleep_states(&self) -> impl Iterator<Item = (&InstanceAddress, bool)> {
        self.plan
            .groups
            .iter()
            .zip(&self.plan.group_states)
            .map(|(g, s)| (&g.key.0, s.asleep.load(Ordering::Relaxed)))
    }

    /// The running plan's number of sleep groups.
    pub(crate) fn sleep_group_count(&self) -> usize {
        self.plan.groups.len()
    }

    /// Whether sleep group `g` is asleep after the last block.
    pub(crate) fn sleep_group_at(&self, g: usize) -> Option<bool> {
        self.plan
            .group_states
            .get(g)
            .map(|s| s.asleep.load(Ordering::Relaxed))
    }

    /// Whether the fault guard muted `instance`.
    pub fn is_muted(&self, instance: &InstanceAddress) -> Option<bool> {
        self.slot(instance).map(|s| s.fault.is_some())
    }

    /// The running plan's sinks (ADR 0022, "the sink handoff"): every
    /// instance whose descriptor declares a sink kind, in instance order
    /// ([`InstanceId`]), with its kind and number of signal inputs. The
    /// engine attaches no meaning to a kind; a driver's [`SinkOutput`](crate::SinkOutput) picks the
    /// sinks it serves and reads their inputs with
    /// [`sink_input_at`](Engine::sink_input_at). Allocates nothing, so a
    /// real-time output may call it when it rebinds after a swap.
    pub fn sinks(&self) -> impl Iterator<Item = Sink<'_>> {
        self.plan
            .cells
            .slots
            .get()
            .iter()
            .zip(&self.plan.instances)
            .enumerate()
            .filter_map(|(i, (slot, address))| {
                Some(Sink {
                    id: InstanceId(i),
                    kind: slot.sink?,
                    address,
                    inputs: slot.signal_in.len(),
                })
            })
    }

    /// The running plan's sources (ADR 0038 §7, the mirror of
    /// [`sinks`](Engine::sinks)): every instance whose descriptor declares a
    /// source kind, in instance order, with its kind and its external rows
    /// (one per signal output row). A driver writes their frames before
    /// each block ([`source_rows_mut`](Engine::source_rows_mut)); rows it
    /// does not write read 0. Allocates nothing.
    pub fn sources(&self) -> impl Iterator<Item = Source<'_>> {
        self.plan
            .cells
            .slots
            .get()
            .iter()
            .zip(&self.plan.instances)
            .enumerate()
            .filter_map(|(i, (slot, address))| {
                Some(Source {
                    id: InstanceId(i),
                    kind: slot.source?,
                    address,
                    rows: slot.external.len(),
                })
            })
    }

    /// The block capacity *K*: the most frames one
    /// [`run_block`](Engine::run_block) runs.
    pub fn capacity(&self) -> usize {
        self.plan.capacity
    }

    /// Source `instance`'s external rows for the next block (ADR 0038 §7):
    /// row-major, [`capacity`](Engine::capacity) frames each; the driver
    /// writes frames `0..k` of each row before
    /// [`run_block(k)`](Engine::run_block). `None` for an instance that is
    /// not a source. Every block reads them and leaves them at 0, so a row
    /// not written reads 0. Allocates nothing.
    pub fn source_rows_mut(&mut self, instance: InstanceId) -> Option<&mut [f64]> {
        let rows = self
            .plan
            .cells
            .slots
            .get()
            .get(instance.0)?
            .external
            .clone();
        if rows.is_empty() {
            return None;
        }
        let k = self.plan.capacity;
        self.plan.external.get_mut(rows.start * k..rows.end * k)
    }

    /// The address of `instance`.
    pub fn instance_address(&self, instance: InstanceId) -> Option<&InstanceAddress> {
        self.plan.instances.get(instance.0)
    }

    /// The frames the last [`run_block`](Engine::run_block) ran.
    pub fn block_frames(&self) -> usize {
        self.block_frames
    }

    /// Signal input `input` of `instance` (in port order) at frame `f` of the
    /// last block ([`block_frames`](Engine::block_frames)): the sum the
    /// executor computed, whether or not the instance itself is suspended or
    /// muted. How a sink's inputs are handed to a driver (ADR 0022).
    pub fn sink_input_at(&self, instance: InstanceId, input: usize, f: usize) -> Option<f64> {
        let slot = self.plan.cells.slots.get().get(instance.0)?;
        if input >= slot.signal_in.len() {
            return None;
        }
        let s = slot.signal_in.start + input;
        self.plan
            .cells
            .signal_in
            .get()
            .get(s * self.plan.capacity + f)
            .copied()
    }

    /// The index of parameter `port` in the running plan, for
    /// [`parameter_at_frame`](Engine::parameter_at_frame).
    pub fn parameter_index(&self, port: &PortAddress) -> Option<usize> {
        match self.role(port)? {
            Role::Param(j) => Some(j),
            _ => None,
        }
    }

    /// The effective value of parameter `j` at frame `f` of the last block, as
    /// [`parameter`](Engine::parameter) gave it after that frame.
    pub fn parameter_at_frame(&self, j: usize, f: usize) -> Option<f64> {
        self.plan
            .cells
            .param_rows
            .get()
            .get(j * self.plan.capacity + f)
            .copied()
    }

    /// The index of signal output `port` in the running plan, for
    /// [`signal_output_at`](Engine::signal_output_at).
    pub fn signal_output_index(&self, port: &PortAddress) -> Option<usize> {
        match self.role(port)? {
            Role::SignalOut(o) => Some(o),
            _ => None,
        }
    }

    /// The first row and the number of rows of signal or vector output
    /// `port` in the running plan (1 for a signal, N for a vector of N), for
    /// [`signal_output_at`](Engine::signal_output_at). Allocates nothing.
    pub fn signal_output_rows(&self, port: &PortAddress) -> Option<(usize, usize)> {
        let (id, role) = self.plan.role_of(port)?;
        let Role::SignalOut(o) = role else {
            return None;
        };
        let rows = self
            .plan
            .output_ports
            .get(o..)
            .unwrap_or(&[])
            .iter()
            .take_while(|p| p.0 == id)
            .count();
        Some((o, rows))
    }

    /// Signal output `o` at frame `f` of the last block
    /// ([`block_frames`](Engine::block_frames)), as its readers saw it (fades
    /// included): the row [`signal_output`](Engine::signal_output) reads its
    /// last frame from.
    pub fn signal_output_at(&self, o: usize, f: usize) -> Option<f64> {
        self.plan
            .cells
            .outputs
            .get()
            .get(o * self.plan.capacity + f)
            .copied()
    }

    /// The index of signal input `port` in the running plan, for
    /// [`signal_input_at`](Engine::signal_input_at).
    pub fn signal_input_index(&self, port: &PortAddress) -> Option<usize> {
        match self.role(port)? {
            Role::SignalIn(k) => Some(k),
            _ => None,
        }
    }

    /// Signal input `k` at frame `f` of the last block: the sum of its
    /// sources, each scaled, as the executor computed it (the row
    /// [`signal_input`](Engine::signal_input) reads its last frame from).
    pub fn signal_input_at(&self, k: usize, f: usize) -> Option<f64> {
        self.plan
            .cells
            .signal_in
            .get()
            .get(k * self.plan.capacity + f)
            .copied()
    }
}
