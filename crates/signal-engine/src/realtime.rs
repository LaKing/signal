//! The real-time runner (M2-3, ADR 0006, 0011): a [`Runner`] that a driver's
//! audio callback calls, and the [`Controller`] that feeds it from the control
//! thread. They share nothing but `rtrb` SPSC queues (`docs/architecture.md`,
//! "Threads"). Normative description: `docs/realtime-rules.md`, "The runner",
//! and `docs/semantics.md` §12, "Real-time runner".
//!
//! The runner hands each block's sink inputs to the driver's
//! [`SinkOutput`](crate::sink::SinkOutput) (ADR 0022); what they become on a device is the output
//! adapter's (`signal-output`). A callback that does not return is not
//! contained, only detected ([`RealtimeConfig::hang_periods`], M2.7-9).
//!
//! [`Runner::process`] allocates, frees, locks and blocks nowhere: every
//! queue and buffer is sized in [`realtime`], and everything that owns heap
//! memory (pushed events and addresses, replaced plans) goes back to the
//! control thread to be dropped there.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rtrb::RingBuffer;
use signal_core::{Frame, InstanceAddress, Registry};
use signal_graph::ExecutionPlan;

use crate::cores::realtime_threads;
use crate::engine::{Engine, EngineConfig, ExternalEvent, PlanState, PreparedSwap, Schedule};
use crate::fade::fade_frames;
use crate::wake::{MakeWaiter, RtOptions};

mod controller;
mod messages;
mod runner;
#[cfg(test)]
mod tests;

pub use controller::Controller;
use controller::NEXT_CONTROLLER;
pub(crate) use messages::HangProbe;
pub use messages::{
    BoundaryLine, BoundaryOutcome, Command, CommandId, ControlError, ControlSink, HangLine,
    Outcome, Report, RunnerStatus, SentCommand, SinksChanged, Stamp,
};
pub use runner::Runner;

/// The capacities and timing of a real-time run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RealtimeConfig {
    /// The engine's configuration. Its `queue_capacity` also bounds the
    /// commands in flight.
    pub engine: EngineConfig,
    /// The device's nominal buffer in frames.
    pub buffer_frames: u64,
    /// What [`Stamp::Default`] adds to the current frame.
    pub latency_frames: u64,
    /// The command queue's capacity, and so the most commands in flight.
    pub commands: usize,
    /// The log queue's capacity, in records.
    pub log: usize,
    /// The capacity of the driver output's meter queue, in meters
    /// (`signal-output`'s audio meters); the engine keeps none.
    pub meters: usize,
    /// The parameter queue's capacity, in parameter values.
    pub parameters: usize,
    /// The status queue's capacity.
    pub status: usize,
    /// The boundary-data queue's capacity, in `f32` words (M2.7-4): the
    /// delivered results carried with `Delivered` records when the engine
    /// records them ([`EngineConfig::record_boundary_data`]). 0, the
    /// default, makes no queue.
    pub boundary_data: usize,
    /// The wake policy, the computation budget and the wake-up trace
    /// (M2.7-1); the default is the behaviour before it.
    pub rt: RtOptions,
    /// Hang detection (M2.7-9): a callback still running this many periods
    /// (`buffer_frames`) after [`Controller::poll`] first saw it is counted
    /// and reported with the instances still running
    /// ([`ControlSink::hang`]). 0 turns it off. Detection, not recovery: a
    /// call that never returns is not contained.
    pub hang_periods: u32,
}

impl RealtimeConfig {
    /// The default [`buffer_frames`](RealtimeConfig::buffer_frames).
    pub const DEFAULT_BUFFER_FRAMES: u64 = 512;

    /// A configuration with default capacities and a latency of two buffers
    /// of [`DEFAULT_BUFFER_FRAMES`](RealtimeConfig::DEFAULT_BUFFER_FRAMES).
    pub fn new(sample_rate: u32, seed: u64) -> RealtimeConfig {
        RealtimeConfig::with_buffer(sample_rate, seed, RealtimeConfig::DEFAULT_BUFFER_FRAMES)
    }

    /// A configuration for a device buffer of `buffer_frames`: the latency
    /// is two buffers, and the engine runs blocks of up to the buffer, at
    /// most [`EngineConfig::DEFAULT_BLOCK_CAPACITY`] frames (ADR 0019 §1).
    pub fn with_buffer(sample_rate: u32, seed: u64, buffer_frames: u64) -> RealtimeConfig {
        let block = usize::try_from(buffer_frames)
            .unwrap_or(usize::MAX)
            .clamp(1, EngineConfig::DEFAULT_BLOCK_CAPACITY);
        RealtimeConfig {
            engine: EngineConfig {
                block_capacity: block,
                ..EngineConfig::new(sample_rate, seed)
            },
            buffer_frames,
            latency_frames: buffer_frames.saturating_mul(2),
            commands: 1024,
            log: 1 << 16,
            meters: 1024,
            parameters: 1024,
            status: 256,
            boundary_data: 0,
            rt: RtOptions::default(),
            hang_periods: 4,
        }
    }
}

/// How many parameter values the runner reports per callback at most. It
/// goes round the plan's parameters, so each is reported at least every
/// `parameters / PARAMETERS_PER_CALLBACK` callbacks (rounded up).
pub const PARAMETERS_PER_CALLBACK: usize = 64;

/// Each callback reports the states of up to this many sleep groups
/// (ADR 0044 §11), going round the plan's, for observation only.
pub const SLEEP_GROUPS_PER_CALLBACK: usize = 64;

/// The sleep group states in flight to the control thread.
const SLEEP_QUEUE: usize = 1024;

/// A command in the queue.
#[derive(Debug)]
struct Queued {
    id: CommandId,
    requested: Frame,
    command: Command,
}

/// What the audio thread sends back: reports, and what is dropped on the
/// control thread.
#[derive(Debug)]
enum Back {
    Report(Report),
    Event(ExternalEvent),
    Address(InstanceAddress),
    Swap(Box<PreparedSwap>),
}

/// A swap prepared on the control thread by [`Controller::prepare_swap`],
/// not yet sent.
pub struct ReadySwap {
    /// The [`Controller`] that prepared it ([`Controller::send_swap`] sends
    /// it through that one only).
    controller: u64,
    swap: Box<PreparedSwap>,
    mirror: PlanState,
    plan_version: u64,
    target_version: u64,
}

/// A swap waiting for its frame.
#[derive(Debug)]
struct PendingSwap {
    id: CommandId,
    requested: Frame,
    frame: Frame,
    swap: Box<PreparedSwap>,
}

/// Builds a real-time run of `plan`: the [`Runner`] for the audio thread and
/// the [`Controller`] for the control thread. Which of the plan's sinks the
/// run serves, and how, is the driver's [`SinkOutput`](crate::sink::SinkOutput)'s (ADR 0022); a swap
/// must keep the plan's sinks ([`SinksChanged`]).
pub fn realtime(
    plan: &ExecutionPlan,
    registry: &Registry,
    config: RealtimeConfig,
) -> Result<(Runner, Controller), ControlError> {
    realtime_with(plan, registry, config, None)
}

/// [`realtime`], with `make` making the workers' [`Waiter`](crate::Waiter)
/// for the `semaphore` policy (the driver's: Mach semaphores in
/// `signal-audio`). Without one the `semaphore` workers park.
pub fn realtime_with(
    plan: &ExecutionPlan,
    registry: &Registry,
    config: RealtimeConfig,
    make: Option<MakeWaiter>,
) -> Result<(Runner, Controller), ControlError> {
    // Auto in real time: one performance core fewer (`realtime_threads`).
    let mut config = config;
    if config.engine.threads == 0 {
        config.engine.threads = realtime_threads();
    }
    // A latent module's due result is never waited for (ADR 0019 §3).
    config.engine.realtime = true;
    let rate = u128::from(config.engine.sample_rate.max(1));
    let period_ns = u128::from(config.buffer_frames) * 1_000_000_000 / rate;
    let period_ns = u64::try_from(period_ns).unwrap_or(u64::MAX);
    // The real-time schedule (`Schedule::realtime`: the default since the
    // M2.6-5 device check), unless the caller chose a schedule.
    if config.engine.schedule == Schedule::DEFAULT {
        config.engine.schedule = Schedule::realtime(period_ns, config.engine.threads);
    }
    // The wake policy and its budget (M2.7-1): timing only.
    config.engine.schedule.policy = config.rt.policy;
    config.engine.schedule.budget_ns = config.rt.computation.of_ns(period_ns);
    config.engine.schedule.trace = config.rt.trace;
    let mut engine = Engine::with_waiter(plan, registry, config.engine, Vec::new(), make)
        .map_err(ControlError::Engine)?;
    let mirror = PlanState::mirror(plan, registry, config.engine).map_err(ControlError::Engine)?;
    let sinks = mirror.sinks();
    let hang = Arc::new(HangProbe::new(engine.config().threads));
    engine.set_hang_probe(Arc::clone(&hang));

    // Every command returns one report and one item to drop: the return
    // queue holds twice the commands in flight.
    let limit = config.commands.min(config.engine.queue_capacity).max(1);
    let (command_tx, command_rx) = RingBuffer::new(limit);
    let (back_tx, back_rx) = RingBuffer::new(2 * limit);
    let (log_tx, log_rx) = RingBuffer::new(config.log.max(1));
    let (parameter_tx, parameter_rx) = RingBuffer::new(config.parameters.max(1));
    let (sleep_tx, sleep_rx) = RingBuffer::new(SLEEP_QUEUE);
    let (status_tx, status_rx) = RingBuffer::new(config.status.max(1));
    let (data_tx, data_rx) = match config.boundary_data {
        0 => (None, None),
        words => {
            let (tx, rx) = RingBuffer::new(words);
            (Some(tx), Some(rx))
        }
    };
    let target = engine.swap_target();

    let hang_after = (config.hang_periods > 0)
        .then(|| Duration::from_nanos(period_ns).saturating_mul(config.hang_periods));
    let runner = Runner {
        engine,
        bound: false,
        hang: Arc::clone(&hang),
        commands: command_rx,
        back: back_tx,
        log: log_tx,
        parameters: parameter_tx,
        next_parameter: 0,
        sleeps: sleep_tx,
        next_sleep: 0,
        status: status_tx,
        data: data_tx,
        pending: VecDeque::with_capacity(limit),
        held: VecDeque::with_capacity(2 * limit),
        last_event: Frame::ZERO,
        last_edit: Frame::ZERO,
        last_suspend: None,
        last_swap: None,
        counts: RunnerStatus::default(),
        rt: config.rt,
    };
    let controller = Controller {
        commands: command_tx,
        back: back_rx,
        log: log_rx,
        parameters: parameter_rx,
        sleeps: sleep_rx,
        status: status_rx,
        data: data_rx,
        words: Vec::with_capacity(config.boundary_data),
        registry: registry.clone(),
        target,
        mirrors: VecDeque::from([(0, mirror)]),
        sinks,
        hang,
        hang_after,
        watch: None,
        hangs: 0,
        latency: config.latency_frames,
        fade: fade_frames(config.engine.sample_rate),
        next_id: 1,
        sent: BTreeMap::new(),
        outstanding: 0,
        limit,
        latest: RunnerStatus::default(),
        command_overflows: 0,
        desynchronised: false,
        id: NEXT_CONTROLLER.fetch_add(1, Ordering::Relaxed),
    };
    Ok((runner, controller))
}
