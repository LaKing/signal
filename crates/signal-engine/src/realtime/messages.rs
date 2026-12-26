//! What passes between a [`Controller`](crate::realtime::controller::Controller) and its [`Runner`](crate::realtime::runner::Runner).

use std::fmt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use signal_core::{Frame, InstanceAddress, LossCause, PortAddress, SinkKind};

use crate::engine::{ExternalEvent, InputDiscards, ParameterValue, PreparedSwap};
use crate::error::EngineError;
use crate::log::{EngineFailure, LogLine};

/// The id of a command sent through the [`Controller`](crate::realtime::controller::Controller): 1, 2, 3, … in send
/// order. An event's id is also its sequence number.
pub type CommandId = u64;

/// When a command is requested to apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stamp {
    /// The current frame (as last reported) plus the latency.
    Default,
    /// This frame.
    At(Frame),
}

/// A command on its way to the audio thread.
#[derive(Debug)]
pub enum Command {
    /// An external event, stamped with its requested frame.
    Event(ExternalEvent),
    /// A suspend of an instance.
    Suspend(InstanceAddress),
    /// A resume of an instance.
    Resume(InstanceAddress),
    /// A prepared plan swap.
    Swap(Box<PreparedSwap>),
}

/// A command and the control side's copy of what it is, kept until it is
/// reported.
#[derive(Clone, Debug, PartialEq)]
pub enum SentCommand {
    /// An external event; its `frame` is the requested frame.
    Event(ExternalEvent),
    /// A suspend.
    Suspend(InstanceAddress),
    /// A resume.
    Resume(InstanceAddress),
    /// A swap to a plan of this [`ExecutionPlan::version`](signal_graph::ExecutionPlan::version).
    Swap {
        /// The swapped-in plan's own version.
        plan_version: u64,
    },
}

/// What became of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// An event, suspend or resume was handed to the engine; it applies at
    /// the report's frame.
    Scheduled,
    /// A swap was committed at the report's frame; the engine's plan version
    /// is now `version`.
    Committed {
        /// The engine's plan version after the swap.
        version: u64,
    },
    /// The engine refused it; it has no effect.
    Refused,
}

/// A command's outcome, from the audio thread. A command whose `frame` is
/// after its `requested` frame was late: it applies on the next frame that
/// had not yet run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    /// The command.
    pub id: CommandId,
    /// The frame it was stamped for.
    pub requested: Frame,
    /// Its effective frame (for a refusal, the next frame when it was refused).
    pub frame: Frame,
    /// What became of it.
    pub outcome: Outcome,
}

impl Report {
    /// Whether it applies after the frame it was stamped for.
    pub fn is_late(&self) -> bool {
        self.frame > self.requested
    }
}

/// The runner's counters, cumulative since the start, and where it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunnerStatus {
    /// The next frame the runner will run.
    pub next_frame: Frame,
    /// The engine's plan version.
    pub version: u64,
    /// Callbacks run.
    pub callbacks: u64,
    /// Commands that applied after the frame they were stamped for.
    pub late: u64,
    /// Commands the engine refused (a full engine queue, a refused commit).
    pub refused: u64,
    /// Log records dropped because the log queue was full.
    pub log_overflows: u64,
    /// Parameter values dropped because the parameter queue was full.
    pub parameter_overflows: u64,
    /// Statuses not sent because the status queue was full (or returns were
    /// held back).
    pub status_overflows: u64,
    /// Returned items held on the audio thread because the return queue was
    /// full. The in-flight limit keeps this at 0.
    pub return_stalls: u64,
    /// The engine's [`log_overflows`](crate::Engine::log_overflows).
    pub engine_log_overflows: u64,
    /// The engine's [`late_results`](crate::Engine::late_results): due results of
    /// latent (GPU-backed) modules that were not in when due (ADR 0019 §3).
    pub late_results: u64,
    /// The engine's [`delivered_results`](crate::Engine::delivered_results): due
    /// results of latent modules delivered (M2.7-4).
    pub delivered_results: u64,
    /// Delivered results whose data was dropped because the boundary-data
    /// queue was full (or there is none): their records say `lost`, as do
    /// those whose data did not fit the engine's block buffer
    /// ([`Engine::boundary_data_overflows`](crate::engine::Engine::boundary_data_overflows)).
    pub boundary_data_overflows: u64,
    /// The engine's [`input_overflows`](crate::Engine::input_overflows).
    pub input_overflows: u64,
    /// The engine's [`input_discards`](crate::Engine::input_discards).
    pub input_discards: InputDiscards,
    /// The engine's [`failure`](crate::Engine::failure): it stopped, and the runner
    /// runs no frame from the failed block's first frame on (the frames of
    /// earlier blocks of that callback stand, `docs/semantics.md` §14).
    pub failure: Option<EngineFailure>,
}

/// What [`Controller::poll`](crate::realtime::controller::Controller::poll) hands out. Every method has an empty default.
pub trait ControlSink {
    /// A command's outcome, with the control side's copy of the command.
    fn report(&mut self, _report: &Report, _command: &SentCommand) {}
    /// A log record of a frame, with addresses.
    fn log(&mut self, _line: LogLine<'_>) {}
    /// A parameter's base and effective value at the end of a callback
    /// (observation only: it never feeds back into the run).
    fn parameter(&mut self, _port: &PortAddress, _value: ParameterValue) {}
    /// A sleep group's state, by its members address (ADR 0044 §11): each
    /// group's at least every few callbacks (observation only).
    fn sleep(&mut self, _members: &InstanceAddress, _asleep: bool) {}
    /// The newest runner status `poll` read (M2.7-4): its cumulative counts
    /// let a recorder tell whether it received every boundary record. Call
    /// it once more with the stopped [`Runner`](crate::realtime::runner::Runner)'s own status, whose last
    /// status may not have reached the control thread.
    fn status(&mut self, _status: &RunnerStatus) {}
    /// A latent instance's due block (M2.7-4): its result was delivered (with
    /// its data when the run carries it) or missed (also a `late_result`
    /// fault in [`log`](ControlSink::log)).
    fn boundary(&mut self, _line: BoundaryLine<'_>) {}
    /// A callback that has not returned after
    /// [`hang_periods`](crate::RealtimeConfig::hang_periods) periods (M2.7-9), once
    /// per callback: a diagnosis, not part of the run (no session or engine
    /// log records it).
    fn hang(&mut self, _line: HangLine<'_>) {}
    /// Called last: every command whose effective frame is before `next_frame`
    /// has been reported (if a status reached the control thread).
    fn frontier(&mut self, _next_frame: Frame) {}
}

/// The outcome of a latent instance's due block, as
/// [`ControlSink::boundary`] receives it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoundaryLine<'a> {
    /// The due frame.
    pub frame: Frame,
    /// The instance.
    pub address: &'a InstanceAddress,
    /// Delivered or missed.
    pub outcome: BoundaryOutcome<'a>,
}

/// What happened to a due result.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoundaryOutcome<'a> {
    /// It arrived in time.
    Delivered {
        /// Its words, when the run carries delivered results.
        data: Option<&'a [f32]>,
        /// Its words were carried but did not reach the control thread.
        data_lost: bool,
        /// The FNV-1a 64 of its words (M2.7-8), always.
        fnv1a64: u64,
    },
    /// It did not (a `late_result` fault).
    Missed {
        /// Why it was lost, when the module said (M2.7-5).
        cause: Option<LossCause>,
    },
}

/// A callback that has not returned ([`ControlSink::hang`], M2.7-9).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HangLine<'a> {
    /// The callback, counted from 0.
    pub callback: u64,
    /// How long it has been running since the control thread first saw it
    /// (at least [`hang_periods`](crate::RealtimeConfig::hang_periods) periods).
    pub waited: Duration,
    /// The instances whose primitive call had not returned, one per thread
    /// lane, in lane order (the calling thread first).
    pub running: &'a [InstanceAddress],
}

/// Where a real-time run's threads say what they are calling, for hang
/// detection (M2.7-9): the callback count (odd while a callback runs), the
/// plan version, and per thread lane the instance whose primitive call is
/// running. Relaxed atomic stores only: the audio thread and the workers
/// never wait on it; the control thread reads a snapshot.
#[derive(Debug)]
pub(crate) struct HangProbe {
    /// Callback starts and ends, each counted.
    pub(super) edges: AtomicU64,
    /// The engine's plan version, as of the last block.
    pub(super) version: AtomicU64,
    /// Per lane: the instance's index + 1 while its call runs, else 0.
    pub(super) running: Box<[AtomicUsize]>,
}

impl HangProbe {
    pub(super) fn new(lanes: usize) -> HangProbe {
        HangProbe {
            edges: AtomicU64::new(0),
            version: AtomicU64::new(0),
            running: (0..lanes.max(1)).map(|_| AtomicUsize::new(0)).collect(),
        }
    }

    /// Lane `lane` calls instance `i`.
    #[inline(always)]
    pub(crate) fn enter(&self, lane: usize, i: usize) {
        if let Some(slot) = self.running.get(lane) {
            slot.store(i.saturating_add(1), Ordering::Relaxed);
        }
    }

    /// Lane `lane`'s call returned (or unwound and was caught).
    #[inline(always)]
    pub(crate) fn leave(&self, lane: usize) {
        if let Some(slot) = self.running.get(lane) {
            slot.store(0, Ordering::Relaxed);
        }
    }

    pub(super) fn edge(&self) {
        self.edges.fetch_add(1, Ordering::Release);
    }
}

/// Discards everything.
impl ControlSink for () {}

/// Why a [`Controller`](crate::realtime::controller::Controller) refused something, or [`realtime`](crate::realtime::realtime) a plan.
#[derive(Debug)]
pub enum ControlError {
    /// The engine refused the plan.
    Engine(EngineError),
    /// The plan's sinks do not suit the driver's output (its own error), or
    /// a swap changes them ([`SinksChanged`]).
    Sink(Box<dyn std::error::Error + Send + Sync>),
    /// The command queue is full, or as many commands as the queues can
    /// return are in flight; the command is handed back.
    Full(Command),
    /// A swap was refused at its commit, so the Controller's mirror no longer
    /// matches the engine: no further swap is sent.
    Desynchronised,
}

impl fmt::Display for ControlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ControlError::Engine(error) => write!(f, "{error}"),
            ControlError::Sink(error) => write!(f, "{error}"),
            ControlError::Full(_) => f.write_str("the command queue is full"),
            ControlError::Desynchronised => {
                f.write_str("a swap was refused at its commit; no further swap is sent")
            }
        }
    }
}

impl std::error::Error for ControlError {}

/// A swap's plan does not declare the same sinks (kind, address, signal
/// inputs) as the plan the run started with ([`ControlError::Sink`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SinksChanged {
    /// The sinks the run started with, in instance order ([`InstanceId`](crate::log::InstanceId)).
    pub before: Vec<(InstanceAddress, SinkKind, usize)>,
    /// The swapped-in plan's sinks.
    pub after: Vec<(InstanceAddress, SinkKind, usize)>,
}

impl fmt::Display for SinksChanged {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a swap must keep the run's sinks")?;
        for (address, _, inputs) in &self.before {
            write!(f, " {address} ({inputs} inputs)")?;
        }
        f.write_str("; the new plan's:")?;
        for (address, _, inputs) in &self.after {
            write!(f, " {address} ({inputs} inputs)")?;
        }
        Ok(())
    }
}

impl std::error::Error for SinksChanged {}
