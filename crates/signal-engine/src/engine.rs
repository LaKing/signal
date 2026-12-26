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
use std::mem;
use std::ops::Range as Span;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use signal_core::{
    BlockLatency, Combine, DirectPrimitive, Direction, Due, Event, EventPayload, EventSink,
    Feedthrough, Frame, Inputs, InstanceAddress, LossCause, MAX_VECTOR_WIDTH, ModuleDescriptor,
    Outputs, PortAddress, PortKind, PortShape, PrepareContext, Primitive, Range, Registry,
    RngStream, SinkKind, SourceKind, StateOutputPrimitive, Table, fnv1a64_words,
};
use signal_graph::ExecutionPlan;

use crate::cores::performance_cores;
use crate::error::EngineError;
use crate::fade::{FAULT_FADE_FRAMES, Fade, fade_frames, fade_in, fade_out};
use crate::log::{
    DiscardReason, EngineFailure, FaultReason, InstanceId, LineSource, LogLine, LogRecord,
    LogSource, PortId,
};
use crate::parameter::{Applied, Base, effective};
use crate::pool::Pool;
use crate::realtime::HangProbe;
#[cfg(feature = "test-hooks")]
use crate::shared::HookPoint;
use crate::shared::{Access, CallView, Layout, Parts, PlanCells, Reader, Window, caught};
use crate::tasks::{DEFAULT_COST_NS, Tasks, tasks};
use crate::units::{GroupSpec, Unit, Units, grouped};
use crate::wake::{MakeWaiter, RtPolicy};

mod config;
mod edits;
mod guard;
mod plan;
mod run;
mod segment;
mod sources;
mod swap;
mod view;
mod whole;

use guard::*;
pub(crate) use plan::PlanState;
use plan::*;
use run::*;
use sources::*;
pub use swap::PreparedSwap;
pub(crate) use swap::{SwapTarget, prepare_swap};

pub(crate) use config::StagedBoundary;
pub use config::{
    EditFull, EngineConfig, ExternalEvent, ExternalFull, MAX_PREPARED_BYTES, MAX_RESERVED_BYTES,
    Schedule, Scripted,
};
use config::{PushedBoundary, footprint};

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

    /// [`new`](Engine::new), with `make` making the workers' [`Waiter`](crate::wake::Waiter)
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
}
