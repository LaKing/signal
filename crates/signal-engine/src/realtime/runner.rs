//! The real-time side ([`Runner`]).

use std::collections::VecDeque;
use std::mem;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rtrb::{Consumer, Producer, PushError};
use signal_core::Frame;

use super::messages::{Command, CommandId, HangProbe, Outcome, Report, RunnerStatus};
use super::{Back, PARAMETERS_PER_CALLBACK, PendingSwap, Queued, SLEEP_GROUPS_PER_CALLBACK};
use crate::engine::{EditFull, Engine, ExternalFull, ParameterValue, ScheduleStats};
use crate::log::LogRecord;
use crate::pool::Workers;
#[cfg(feature = "test-hooks")]
use crate::shared::HookPoint;
use crate::sink::SinkOutput;
use crate::wake::{RtOptions, WakeStats};

/// The audio-thread half of a real-time run: owns the [`Engine`]; a driver's
/// audio callback calls [`process`](Runner::process) with its output
/// (`signal-output` wraps it for audio devices).
pub struct Runner {
    pub(super) engine: Engine,
    /// Whether an output has been bound (before the first block).
    pub(super) bound: bool,
    pub(super) hang: Arc<HangProbe>,
    pub(super) commands: Consumer<Queued>,
    pub(super) back: Producer<Back>,
    pub(super) log: Producer<(u64, LogRecord)>,
    /// (plan version, parameter index, value).
    pub(super) parameters: Producer<(u64, usize, ParameterValue)>,
    /// The parameter the next callback reports first.
    pub(super) next_parameter: usize,
    /// (plan version, sleep group index, asleep).
    pub(super) sleeps: Producer<(u64, usize, bool)>,
    /// The sleep group the next callback reports first.
    pub(super) next_sleep: usize,
    pub(super) status: Producer<RunnerStatus>,
    /// Delivered results carried with `Delivered` records, if recorded.
    pub(super) data: Option<Producer<f32>>,
    /// Swaps waiting for their frame, in frame order.
    pub(super) pending: VecDeque<PendingSwap>,
    /// Returned items the return queue had no room for (never dropped here).
    pub(super) held: VecDeque<Back>,
    pub(super) last_event: Frame,
    pub(super) last_edit: Frame,
    /// The last suspend's effective frame: a swap commits no sooner than its
    /// fade's end ([`Engine::removal_swap_frame`]).
    pub(super) last_suspend: Option<Frame>,
    pub(super) last_swap: Option<Frame>,
    pub(super) counts: RunnerStatus,
    pub(super) rt: RtOptions,
}

impl Runner {
    /// Runs one callback of `frames` frames, handing each block's sink
    /// inputs to `output` (ADR 0022). In order:
    /// 1. takes the queued commands, each at its effective frame: events,
    ///    suspends and resumes go to the engine, swaps wait for their frame;
    ///    on the first callback, binds `output` ([`SinkOutput::bind`]);
    /// 2. runs the frames in blocks of up to the engine's block capacity,
    ///    split at the frame of every command (a swap is committed at a
    ///    block's first frame, ADR 0019 §1, and `output` binds again there);
    ///    after each block calls [`SinkOutput::block`] and pushes the block's
    ///    log records, frame by frame;
    /// 3. pushes the base and effective value of up to
    ///    [`PARAMETERS_PER_CALLBACK`] parameters (going round the plan's
    ///    parameters), returns used input for dropping, and pushes the status.
    ///
    /// Returns the frames it ran: fewer than `frames` once the engine has
    /// stopped (`docs/semantics.md` §14). Allocates, frees, locks and blocks
    /// nowhere (with an output that does not); a full log or status queue is
    /// counted.
    pub fn process(&mut self, frames: usize, output: &mut impl SinkOutput) -> usize {
        // Hang detection (M2.7-9): odd while the callback runs.
        self.hang.edge();
        // The wake policy's callback start (timing only, M2.7-1).
        self.engine.begin_callback(frames);
        self.collect();
        if !self.bound {
            // The handoff's contract: `bind` before the first block.
            output.bind(&self.engine);
            self.bound = true;
        }
        let mut done = 0;
        while done < frames {
            let ran = self.block(output, frames - done);
            if ran == 0 {
                break;
            }
            done += ran;
        }
        self.finish();
        self.engine.end_callback();
        self.hang.edge();
        done
    }

    /// The engine, for a driver's output to inspect before the first
    /// callback (the first callback binds it, [`SinkOutput::bind`]).
    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// The wake policy, computation budget and trace it was built with: the
    /// driver sets the workers' time-constraint computation from it.
    pub fn rt_options(&self) -> RtOptions {
        self.rt
    }

    /// The engine's wake-up trace ([`RtOptions::trace`]), if kept and there
    /// are workers.
    pub fn wake_stats(&self) -> Option<WakeStats> {
        self.engine.wake_stats()
    }

    /// Why the `semaphore` policy's waiter could not be made (its workers
    /// park instead).
    pub fn waiter_error(&self) -> Option<&str> {
        self.engine.waiter_error()
    }

    /// The next frame it will run.
    pub fn next_frame(&self) -> Frame {
        self.engine.next_frame()
    }

    /// The engine's worker threads ([`Engine::workers`]), for the driver.
    pub fn workers(&self) -> Workers {
        self.engine.workers()
    }

    /// The engine's [`set_task_hook`](Engine::set_task_hook). Tests only
    /// (feature `test-hooks`).
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn set_task_hook(&mut self, hook: Option<fn(HookPoint)>) {
        self.engine.set_task_hook(hook);
    }

    /// The engine's [`schedule_stats`](Engine::schedule_stats).
    #[doc(hidden)]
    pub fn schedule_stats(&self) -> ScheduleStats {
        self.engine.schedule_stats()
    }

    /// Its counters now (what the next status will say).
    pub fn status(&self) -> RunnerStatus {
        RunnerStatus {
            next_frame: self.engine.next_frame(),
            version: self.engine.version(),
            ..self.counts
        }
    }

    /// Takes the queued commands, unless returned items are still held.
    pub(super) fn collect(&mut self) {
        while let Some(item) = self.held.pop_front() {
            if let Err(PushError::Full(item)) = self.back.push(item) {
                self.held.push_front(item);
                return;
            }
        }
        while let Ok(queued) = self.commands.pop() {
            self.take(queued);
        }
    }

    /// One command, at its effective frame: the latest of its stamp, the next
    /// frame, and the last of its kind (`docs/session-format.md` §4).
    fn take(&mut self, queued: Queued) {
        let Queued {
            id,
            requested,
            command,
        } = queued;
        let next = self.engine.next_frame();
        match command {
            Command::Event(event) => {
                let frame = requested.max(next).max(self.last_event);
                match self.engine.push_external(event) {
                    Ok(()) => {
                        self.last_event = frame;
                        self.report(id, requested, frame, Outcome::Scheduled);
                    }
                    Err(ExternalFull(event)) => {
                        self.report(id, requested, next, Outcome::Refused);
                        self.send_back(Back::Event(event));
                    }
                }
            }
            Command::Suspend(address) => {
                let pushed = self.engine.push_suspend(address, requested);
                if let Some(frame) = self.edit_taken(id, requested, next, pushed) {
                    self.last_suspend = Some(frame);
                }
            }
            Command::Resume(address) => {
                let pushed = self.engine.push_resume(address, requested);
                self.edit_taken(id, requested, next, pushed);
            }
            Command::Swap(swap) => {
                let mut frame = match self.last_swap {
                    Some(last) => requested.max(next).max(Frame(last.0.saturating_add(1))),
                    None => requested.max(next),
                };
                // A removal's swap is stamped at its suspend's fade end; when
                // both arrive late (a control-thread stall), they would take
                // the same frame and the removal would not fade. No swap
                // commits before the last suspend's fade has ended.
                if let Some(suspend) = self.last_suspend {
                    frame = frame.max(self.engine.removal_swap_frame(suspend));
                }
                if self.pending.len() < self.pending.capacity() {
                    self.last_swap = Some(frame);
                    self.pending.push_back(PendingSwap {
                        id,
                        requested,
                        frame,
                        swap,
                    });
                } else {
                    self.report(id, requested, next, Outcome::Refused);
                    self.send_back(Back::Swap(swap));
                }
            }
        }
    }

    /// A suspend or resume handed to the engine: its effective frame is the
    /// latest of its stamp, the next frame and the last edit's. Returns that
    /// frame, or `None` when the engine's queue refused it.
    fn edit_taken(
        &mut self,
        id: CommandId,
        requested: Frame,
        next: Frame,
        pushed: Result<(), EditFull>,
    ) -> Option<Frame> {
        match pushed {
            Ok(()) => {
                let frame = requested.max(next).max(self.last_edit);
                self.last_edit = frame;
                self.report(id, requested, frame, Outcome::Scheduled);
                Some(frame)
            }
            Err(EditFull(address)) => {
                self.report(id, requested, next, Outcome::Refused);
                self.send_back(Back::Address(address));
                None
            }
        }
    }

    /// One block of at most `most` frames: the swap due now, then frames up
    /// to the next swap or command frame, their audio and their log. Returns
    /// the frames it ran.
    pub(super) fn block(&mut self, output: &mut impl SinkOutput, most: usize) -> usize {
        let next = self.engine.next_frame();
        if self.pending.front().is_some_and(|p| p.frame <= next)
            && let Some(mut pending) = self.pending.pop_front()
        {
            match self.engine.commit_swap(&mut pending.swap, next) {
                Ok(()) => {
                    // The Controller sent no plan without the run's sinks.
                    output.bind(&self.engine);
                    let version = self.engine.version();
                    let outcome = Outcome::Committed { version };
                    self.report(pending.id, pending.requested, next, outcome);
                }
                Err(_) => self.report(pending.id, pending.requested, next, Outcome::Refused),
            }
            self.send_back(Back::Swap(pending.swap));
        }

        // Split at the next swap and at the next command's frame (C6).
        let swap = self.pending.front().map(|p| p.frame);
        let command = self.engine.next_command_frame();
        let until = [swap, command]
            .into_iter()
            .flatten()
            .filter(|&at| at > next)
            .map(|at| usize::try_from(at.0 - next.0).unwrap_or(usize::MAX))
            .min()
            .unwrap_or(usize::MAX);
        self.hang
            .version
            .store(self.engine.version(), Ordering::Relaxed);
        let len = most.min(until).min(self.engine.capacity());
        output.sources(&mut self.engine, len);
        let ran = self.engine.run_block(len);
        if ran > 0 {
            output.block(&self.engine, ran);
        }

        let version = self.engine.version();
        let (log, data) = (&mut self.log, &mut self.data);
        let counts = &mut self.counts;
        self.engine.drain_log_with(&mut |record, words| {
            if log.slots() == 0 {
                counts.log_overflows = counts.log_overflows.saturating_add(1);
                return;
            }
            let mut record = *record;
            // The words go first, so a record the controller reads has its
            // words in the data queue already (M2.7-4).
            if let LogRecord::Delivered {
                words: count, lost, ..
            } = &mut record
                && *count > 0
            {
                let sent = data.as_mut().is_some_and(|data| {
                    data.write_chunk_uninit(words.len())
                        .map(|chunk| chunk.fill_from_iter(words.iter().copied()))
                        .is_ok()
                });
                if !sent {
                    *count = 0;
                    *lost = true;
                    counts.boundary_data_overflows =
                        counts.boundary_data_overflows.saturating_add(1);
                }
            }
            if log.push((version, record)).is_err() {
                counts.log_overflows = counts.log_overflows.saturating_add(1);
            }
        });
        ran
    }

    /// After the frames: parameter values, used input back, then the status,
    /// last, so that every report it covers precedes it.
    fn finish(&mut self) {
        self.push_parameters();
        self.push_sleeps();
        let Runner {
            engine,
            back,
            held,
            counts,
            ..
        } = self;
        for event in engine.reclaim_externals() {
            send_back(back, held, &mut counts.return_stalls, Back::Event(event));
        }
        for address in engine.reclaim_edits() {
            send_back(
                back,
                held,
                &mut counts.return_stalls,
                Back::Address(address),
            );
        }
        self.counts.callbacks = self.counts.callbacks.saturating_add(1);
        self.counts.engine_log_overflows = self.engine.log_overflows();
        self.counts.late_results = self.engine.late_results();
        self.counts.delivered_results = self.engine.delivered_results();
        self.counts.input_overflows = self.engine.input_overflows();
        self.counts.input_discards = self.engine.input_discards();
        self.counts.failure = self.engine.failure();
        // A held report would be missing behind this status's frontier.
        if !self.held.is_empty() || self.status.push(self.status()).is_err() {
            self.counts.status_overflows = self.counts.status_overflows.saturating_add(1);
        }
    }

    /// Pushes the next parameters' values, for observation.
    fn push_parameters(&mut self) {
        let count = self.engine.parameter_count();
        let version = self.engine.version();
        for _ in 0..count.min(PARAMETERS_PER_CALLBACK) {
            if self.next_parameter >= count {
                self.next_parameter = 0;
            }
            let index = self.next_parameter;
            self.next_parameter += 1;
            if let Some(value) = self.engine.parameter_at(index)
                && self.parameters.push((version, index, value)).is_err()
            {
                self.counts.parameter_overflows = self.counts.parameter_overflows.saturating_add(1);
                return;
            }
        }
    }

    /// Pushes the next sleep groups' states, for observation (a full
    /// queue drops them: a later callback reports them again).
    fn push_sleeps(&mut self) {
        let count = self.engine.sleep_group_count();
        let version = self.engine.version();
        for _ in 0..count.min(SLEEP_GROUPS_PER_CALLBACK) {
            if self.next_sleep >= count {
                self.next_sleep = 0;
            }
            let index = self.next_sleep;
            self.next_sleep += 1;
            if let Some(asleep) = self.engine.sleep_group_at(index)
                && self.sleeps.push((version, index, asleep)).is_err()
            {
                return;
            }
        }
    }

    pub(super) fn report(
        &mut self,
        id: CommandId,
        requested: Frame,
        frame: Frame,
        outcome: Outcome,
    ) {
        if outcome == Outcome::Refused {
            self.counts.refused = self.counts.refused.saturating_add(1);
        } else if frame > requested {
            self.counts.late = self.counts.late.saturating_add(1);
        }
        let report = Report {
            id,
            requested,
            frame,
            outcome,
        };
        self.send_back(Back::Report(report));
    }

    fn send_back(&mut self, item: Back) {
        send_back(
            &mut self.back,
            &mut self.held,
            &mut self.counts.return_stalls,
            item,
        );
    }
}

/// Pushes `item` to the return queue, or holds it. Never drops it: that
/// would free on the audio thread.
fn send_back(back: &mut Producer<Back>, held: &mut VecDeque<Back>, stalls: &mut u64, item: Back) {
    let item = if held.is_empty() {
        match back.push(item) {
            Ok(()) => return,
            Err(PushError::Full(item)) => item,
        }
    } else {
        item
    };
    *stalls = stalls.saturating_add(1);
    if held.len() < held.capacity() {
        held.push_back(item);
    } else {
        // Unreachable: at most two items per command in flight exist, and
        // the hold has room for all of them. Leaking neither frees nor blocks.
        mem::forget(item);
    }
}
