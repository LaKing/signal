//! The control thread's side ([`Controller`]).

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, PushError};
use signal_core::{EventPayload, Frame, InstanceAddress, PortAddress, Registry, SinkKind};
use signal_graph::ExecutionPlan;

use super::messages::{
    BoundaryLine, BoundaryOutcome, Command, CommandId, ControlError, ControlSink, HangLine,
    HangProbe, Outcome, RunnerStatus, SentCommand, SinksChanged, Stamp,
};
use super::{Back, Queued, ReadySwap};
use crate::engine::{ExternalEvent, ParameterValue, PlanState, SwapTarget, prepare_swap};
use crate::error::EngineError;
use crate::log::{FaultReason, InstanceId, LogLine, LogRecord};

/// The control-thread half of a real-time run: sends commands to the
/// [`Runner`](crate::realtime::runner::Runner), prepares swaps, and drains what it sends back
/// ([`poll`](Controller::poll)). Allocates (it builds plans) but performs no
/// file I/O.
///
/// It keeps a structural mirror of each plan version whose log records may
/// still arrive, and retires older mirrors only when a log record of a newer
/// version is drained; if log overflow drops every record of a version, the
/// older mirror stays until a later record arrives (at most one per swap
/// sent).
pub struct Controller {
    pub(super) commands: Producer<Queued>,
    pub(super) back: Consumer<Back>,
    pub(super) log: Consumer<(u64, LogRecord)>,
    pub(super) parameters: Consumer<(u64, usize, ParameterValue)>,
    pub(super) sleeps: Consumer<(u64, usize, bool)>,
    pub(super) status: Consumer<RunnerStatus>,
    /// Delivered results carried with `Delivered` records, if recorded, and
    /// the words of the one being handed out.
    pub(super) data: Option<Consumer<f32>>,
    pub(super) words: Vec<f32>,
    pub(super) registry: Registry,
    /// The engine and the version the next swap is prepared at.
    pub(super) target: SwapTarget,
    /// Structural mirrors by engine plan version: the newest is the plan the
    /// next swap replaces; older ones read log records not yet drained.
    pub(super) mirrors: VecDeque<(u64, PlanState)>,
    /// The sinks the run started with: a swap must keep them.
    pub(super) sinks: Vec<(InstanceAddress, SinkKind, usize)>,
    /// Hang detection (M2.7-9): the probe, how long a callback may run, the
    /// running callback's count as first seen, when, and whether it was
    /// reported, and the hangs reported.
    pub(super) hang: Arc<HangProbe>,
    pub(super) hang_after: Option<Duration>,
    pub(super) watch: Option<(u64, Instant, bool)>,
    pub(super) hangs: u64,
    pub(super) latency: u64,
    pub(super) fade: u64,
    pub(super) next_id: CommandId,
    pub(super) sent: BTreeMap<CommandId, SentCommand>,
    /// Commands whose returned item has not been dropped yet.
    pub(super) outstanding: usize,
    pub(super) limit: usize,
    pub(super) latest: RunnerStatus,
    pub(super) command_overflows: u64,
    pub(super) desynchronised: bool,
    /// Tells this Controller's [`ReadySwap`]s from another's.
    pub(super) id: u64,
}

/// The id of the next [`Controller`] built (bookkeeping, not semantics).
pub(super) static NEXT_CONTROLLER: AtomicU64 = AtomicU64::new(1);

impl Controller {
    /// Sends an event to `target`, stamped `stamp`; its sequence number is
    /// the returned id.
    pub fn send_event(
        &mut self,
        target: PortAddress,
        payload: EventPayload,
        stamp: Stamp,
    ) -> Result<CommandId, ControlError> {
        let event = ExternalEvent {
            frame: self.frame_of(stamp),
            sequence: self.next_id,
            target,
            payload,
        };
        let sent = SentCommand::Event(event.clone());
        self.send(event.frame, Command::Event(event), sent)
    }

    /// Sends a suspend of `instance` (ADR 0016 §1a), stamped `stamp`.
    pub fn send_suspend(
        &mut self,
        instance: InstanceAddress,
        stamp: Stamp,
    ) -> Result<CommandId, ControlError> {
        let sent = SentCommand::Suspend(instance.clone());
        self.send(self.frame_of(stamp), Command::Suspend(instance), sent)
    }

    /// Sends a resume of `instance`, stamped `stamp`.
    pub fn send_resume(
        &mut self,
        instance: InstanceAddress,
        stamp: Stamp,
    ) -> Result<CommandId, ControlError> {
        let sent = SentCommand::Resume(instance.clone());
        self.send(self.frame_of(stamp), Command::Resume(instance), sent)
    }

    /// Prepares a swap to `plan` here (it allocates) and sends it, stamped
    /// `stamp`. It commits at its effective frame; its report says so. The
    /// plan must keep the run's sinks ([`SinksChanged`]).
    /// [`prepare_swap`](Controller::prepare_swap), then
    /// [`send_swap`](Controller::send_swap).
    pub fn swap(&mut self, plan: &ExecutionPlan, stamp: Stamp) -> Result<CommandId, ControlError> {
        let ready = self.prepare_swap(plan)?;
        self.send_swap(ready, stamp)
    }

    /// Prepares a swap to `plan` (it allocates) without sending anything:
    /// every refusal of [`swap`](Controller::swap) but a full queue happens
    /// here, so a caller can prepare before sending commands the swap
    /// completes (a removal's suspends).
    pub fn prepare_swap(&self, plan: &ExecutionPlan) -> Result<ReadySwap, ControlError> {
        if self.desynchronised {
            return Err(ControlError::Desynchronised);
        }
        let mirror = PlanState::mirror(plan, &self.registry, self.target.config)
            .map_err(ControlError::Engine)?;
        let after = mirror.sinks();
        if after != self.sinks {
            return Err(ControlError::Sink(Box::new(SinksChanged {
                before: self.sinks.clone(),
                after,
            })));
        }
        let old = self
            .mirrors
            .back()
            .map(|(_, state)| state)
            .ok_or(ControlError::Desynchronised)?;
        let swap = prepare_swap(old, self.target, &[], plan, &self.registry)
            .map_err(ControlError::Engine)?;
        Ok(ReadySwap {
            swap: Box::new(swap),
            mirror,
            plan_version: plan.version,
            target_version: self.target.version,
            controller: self.id,
        })
    }

    /// Prepares a swap to `plan` that follows `previous`, not yet sent:
    /// against the plan `previous` swaps in and the plan version it makes,
    /// so the two can be sent one after the other (`previous` first) and
    /// nothing is sent unless both are ready (ADR 0037 §6, a slot's Replace:
    /// an unload, then a load, one frame apart). Refused as
    /// [`prepare_swap`](Controller::prepare_swap) is, and if another
    /// Controller prepared `previous`. Sent without `previous` before it, it
    /// is refused as stale ([`EngineError::StaleSwap`]).
    pub fn prepare_swap_after(
        &self,
        previous: &ReadySwap,
        plan: &ExecutionPlan,
    ) -> Result<ReadySwap, ControlError> {
        if self.desynchronised {
            return Err(ControlError::Desynchronised);
        }
        if previous.controller != self.id {
            return Err(ControlError::Engine(EngineError::StaleSwap));
        }
        let mirror = PlanState::mirror(plan, &self.registry, self.target.config)
            .map_err(ControlError::Engine)?;
        let after = mirror.sinks();
        if after != self.sinks {
            return Err(ControlError::Sink(Box::new(SinksChanged {
                before: self.sinks.clone(),
                after,
            })));
        }
        let target = SwapTarget {
            version: previous.target_version.saturating_add(1),
            ..self.target
        };
        let swap = prepare_swap(&previous.mirror, target, &[], plan, &self.registry)
            .map_err(ControlError::Engine)?;
        Ok(ReadySwap {
            swap: Box::new(swap),
            mirror,
            plan_version: plan.version,
            target_version: target.version,
            controller: self.id,
        })
    }

    /// Sends a swap from [`prepare_swap`](Controller::prepare_swap), stamped
    /// `stamp`. Refused, before anything is queued, if another Controller
    /// prepared it or another swap was sent since it was prepared
    /// ([`EngineError::StaleSwap`]), or as any command is.
    pub fn send_swap(&mut self, ready: ReadySwap, stamp: Stamp) -> Result<CommandId, ControlError> {
        if self.desynchronised {
            return Err(ControlError::Desynchronised);
        }
        if ready.controller != self.id || ready.target_version != self.target.version {
            return Err(ControlError::Engine(EngineError::StaleSwap));
        }
        let sent = SentCommand::Swap {
            plan_version: ready.plan_version,
        };
        let id = self.send(self.frame_of(stamp), Command::Swap(ready.swap), sent)?;
        self.target.version = self.target.version.saturating_add(1);
        self.mirrors.push_back((self.target.version, ready.mirror));
        Ok(id)
    }

    fn send(
        &mut self,
        requested: Frame,
        command: Command,
        sent: SentCommand,
    ) -> Result<CommandId, ControlError> {
        if self.outstanding >= self.limit {
            self.command_overflows = self.command_overflows.saturating_add(1);
            return Err(ControlError::Full(command));
        }
        let id = self.next_id;
        let queued = Queued {
            id,
            requested,
            command,
        };
        if let Err(PushError::Full(queued)) = self.commands.push(queued) {
            self.command_overflows = self.command_overflows.saturating_add(1);
            return Err(ControlError::Full(queued.command));
        }
        self.next_id = id.saturating_add(1);
        self.outstanding += 1;
        self.sent.insert(id, sent);
        Ok(id)
    }

    /// Drains everything the runner sent, without allocating: reads the
    /// newest status, hands each report to `sink` with its command, drops
    /// returned items and replaced plans, hands each log record and parameter
    /// value (read with the plan that wrote it) to `sink`, and calls
    /// [`frontier`](ControlSink::frontier) with the status's next frame.
    /// First it looks for a hung callback
    /// ([`hang_periods`](crate::RealtimeConfig::hang_periods)); reporting one
    /// allocates.
    pub fn poll(&mut self, sink: &mut impl ControlSink) {
        self.watch(sink);
        while let Ok(status) = self.status.pop() {
            self.latest = status;
        }
        let frontier = self.latest.next_frame;
        while let Ok(item) = self.back.pop() {
            match item {
                Back::Report(report) => {
                    if let Some(command) = self.sent.remove(&report.id) {
                        if report.outcome == Outcome::Refused
                            && matches!(command, SentCommand::Swap { .. })
                        {
                            self.desynchronised = true;
                        }
                        sink.report(&report, &command);
                    }
                }
                // Dropped here, on the control thread.
                Back::Event(event) => self.dropped(event),
                Back::Address(address) => self.dropped(address),
                Back::Swap(swap) => self.dropped(swap),
            }
        }
        sink.status(&self.latest);
        while let Ok((version, record)) = self.log.pop() {
            // The log is FIFO: no later record names an older plan.
            while self.mirrors.len() > 1 && self.mirrors.front().is_some_and(|m| m.0 < version) {
                self.mirrors.pop_front();
            }
            let mirror = self.mirrors.iter().find(|m| m.0 == version);
            if let LogRecord::Delivered {
                frame,
                instance,
                words,
                lost,
                fnv1a64,
                ..
            } = record
            {
                // Its words were sent before it: read them even when the
                // record cannot be named, so the next record finds its own.
                self.words.clear();
                let mut data_lost = lost;
                if words > 0 {
                    let read = self.data.as_mut().and_then(|data| {
                        let chunk = data.read_chunk(words as usize).ok()?;
                        let (a, b) = chunk.as_slices();
                        let fits = a.len() + b.len() <= self.words.capacity();
                        if fits {
                            self.words.extend_from_slice(a);
                            self.words.extend_from_slice(b);
                        }
                        chunk.commit_all();
                        fits.then_some(())
                    });
                    data_lost |= read.is_none();
                }
                let address = mirror.and_then(|(_, state)| state.instance_address(instance));
                if let Some(address) = address {
                    let data = (words > 0 && !data_lost).then_some(&self.words[..]);
                    sink.boundary(BoundaryLine {
                        frame,
                        address,
                        outcome: BoundaryOutcome::Delivered {
                            data,
                            data_lost,
                            fnv1a64,
                        },
                    });
                }
                continue;
            }
            if let Some(line) = mirror.and_then(|(_, state)| state.line(&record)) {
                if let LogLine::Fault {
                    frame,
                    address,
                    reason: FaultReason::LateResult,
                    cause,
                    ..
                } = line
                {
                    sink.boundary(BoundaryLine {
                        frame,
                        address,
                        outcome: BoundaryOutcome::Missed { cause },
                    });
                }
                sink.log(line);
            }
        }
        // Values of a plan whose mirror is retired are dropped: a newer
        // plan's values follow.
        while let Ok((version, index, value)) = self.parameters.pop() {
            let mirror = self.mirrors.iter().find(|m| m.0 == version);
            if let Some(port) = mirror.and_then(|(_, state)| state.parameter_port(index)) {
                sink.parameter(port, value);
            }
        }
        while let Ok((version, index, asleep)) = self.sleeps.pop() {
            let mirror = self.mirrors.iter().find(|m| m.0 == version);
            if let Some(members) = mirror.and_then(|(_, state)| state.group_members(index)) {
                sink.sleep(members, asleep);
            }
        }
        sink.frontier(frontier);
    }

    /// The runner's last status that reached this thread.
    pub fn status(&self) -> RunnerStatus {
        self.latest
    }

    /// Callbacks reported hung ([`ControlSink::hang`]).
    pub fn hangs(&self) -> u64 {
        self.hangs
    }

    /// Hang detection (M2.7-9): a callback seen running for
    /// [`hang_periods`](crate::RealtimeConfig::hang_periods) periods is counted
    /// once and reported with the instances whose calls have not returned.
    /// It only reads the probe; nothing reaches the runner.
    pub(super) fn watch(&mut self, sink: &mut impl ControlSink) {
        let Some(after) = self.hang_after else {
            return;
        };
        let edges = self.hang.edges.load(Ordering::Acquire);
        if edges.is_multiple_of(2) {
            self.watch = None;
            return;
        }
        let now = Instant::now();
        let since = match self.watch {
            Some((seen, _, true)) if seen == edges => return,
            Some((seen, since, false)) if seen == edges => since,
            _ => {
                self.watch = Some((edges, now, false));
                now
            }
        };
        let waited = now.duration_since(since);
        if waited < after {
            return;
        }
        self.watch = Some((edges, since, true));
        self.hangs = self.hangs.saturating_add(1);
        let version = self.hang.version.load(Ordering::Relaxed);
        let state = self
            .mirrors
            .iter()
            .find(|m| m.0 == version)
            .map(|(_, state)| state);
        let running: Vec<InstanceAddress> = self
            .hang
            .running
            .iter()
            .filter_map(|slot| slot.load(Ordering::Relaxed).checked_sub(1))
            .filter_map(|i| state.and_then(|state| state.instance_address(InstanceId(i))))
            .cloned()
            .collect();
        sink.hang(HangLine {
            callback: edges / 2,
            waited,
            running: &running,
        });
    }

    /// The frame [`Stamp::Default`] stands for now: the last reported next
    /// frame plus the latency.
    pub fn default_frame(&self) -> Frame {
        Frame(self.latest.next_frame.0.saturating_add(self.latency))
    }

    /// The latency in frames.
    pub fn latency_frames(&self) -> u64 {
        self.latency
    }

    /// The frame to swap out an instance suspended at `suspend`
    /// ([`Engine::removal_swap_frame`](crate::engine::Engine::removal_swap_frame)).
    pub fn removal_swap_frame(&self, suspend: Frame) -> Frame {
        Frame(suspend.0.saturating_add(self.fade))
    }

    /// Commands refused because the queue was full or too many were in
    /// flight.
    pub fn command_overflows(&self) -> u64 {
        self.command_overflows
    }

    /// Commands sent whose returned item has not been dropped yet.
    pub fn in_flight(&self) -> usize {
        self.outstanding
    }

    /// How many more commands can be sent now without being refused as
    /// [`Full`](ControlError::Full): the in-flight limit less those in
    /// flight. A batch that must go out whole checks this first.
    pub fn available(&self) -> usize {
        self.limit.saturating_sub(self.outstanding)
    }

    /// Whether a swap was refused at its commit (no further swap is sent).
    pub fn is_desynchronised(&self) -> bool {
        self.desynchronised
    }

    /// Drops what a command left behind; the command is no longer in flight.
    fn dropped<T>(&mut self, item: T) {
        drop(item);
        self.outstanding = self.outstanding.saturating_sub(1);
    }

    fn frame_of(&self, stamp: Stamp) -> Frame {
        match stamp {
            Stamp::Default => self.default_frame(),
            Stamp::At(frame) => frame,
        }
    }
}
