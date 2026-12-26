//! The recorder of a live run ([`LiveRecorder`]): what the runner reports, as
//! it was applied.

use std::collections::BTreeMap;

use signal_core::{Frame, Registry};
use signal_engine::{
    BoundaryLine, BoundaryOutcome, ControlSink, ExternalEvent, Outcome, Report, RunnerStatus,
    SentCommand,
};
use signal_graph::ExecutionPlan;
use signal_output::inputs::InputRecord;

use super::boundaries::{Boundaries, BoundaryKind, BoundaryRecord};
use super::edits::EditKind;
use super::recorder::{PendingEdit, SessionRecorder};
use super::{InputDevice, InputHistory, SessionError, plan_sources};
use crate::Project;

/// How many refusals a [`LiveRecorder`] without history keeps (the last).
pub const REFUSED_KEPT: usize = 64;

/// A reported command waiting for the frontier.
#[derive(Debug)]
pub(super) enum Applied {
    Swap { plan_version: u64 },
    Edit(PendingEdit),
    Event(ExternalEvent),
}

/// Records a real-time run: the [`ControlSink`] that
/// [`Controller::poll`](signal_output::Controller::poll) feeds (operator
/// decision for M2-3: the engine knows nothing of sessions).
///
/// Reports arrive in the order the runner produced them, which is not the
/// order commands apply: an edit is reported when the runner takes it, a
/// swap when it commits. So reports wait until the runner has run past their
/// frame ([`frontier`](ControlSink::frontier)), and are then recorded in the
/// order the engine applied them: by frame, then swap, edits, events (ADR
/// 0016 §2), then id. Each command is checked against the version running at
/// its own frame; one the recorder refuses is the engine's discard, and is
/// listed in [`refused`](LiveRecorder::refused), not recorded.
///
/// It also records the outcome of every latent module's due block
/// ([`boundary`](ControlSink::boundary), M2.7-4) and, at
/// [`finish`](LiveRecorder::finish), whether it received every one: the
/// runner's counts in the last [`status`](ControlSink::status) must cover the
/// final frame and equal what arrived, with nothing dropped on the way.
pub struct LiveRecorder {
    recorder: SessionRecorder,
    pub(super) registry: Registry,
    /// The project of every swap sent and not yet recorded, by plan version.
    pub(super) swaps: BTreeMap<u64, Project>,
    pending: BTreeMap<(Frame, u8, u64), Applied>,
    pub(super) refused: Vec<String>,
    /// The due blocks' outcomes received.
    pub(super) records: Vec<BoundaryRecord>,
    /// Delivered results whose data was recorded but did not arrive.
    data_lost: u64,
    /// Whether delivered results are recorded with their data.
    record_data: bool,
    /// The newest runner status received.
    status: Option<RunnerStatus>,
    /// The capture sides' records being drained (ADR 0038 §9), when given.
    pub(super) inputs: Option<InputHistory>,
}

impl LiveRecorder {
    /// Records into `recorder`, whose version 0 is the plan the run started
    /// from; `registry` builds the plans of swaps.
    pub fn new(recorder: SessionRecorder, registry: Registry) -> LiveRecorder {
        LiveRecorder {
            recorder,
            registry,
            swaps: BTreeMap::new(),
            pending: BTreeMap::new(),
            refused: Vec::new(),
            records: Vec::new(),
            data_lost: 0,
            record_data: false,
            status: None,
            inputs: None,
        }
    }

    /// Records the run's inputs (ADR 0038 §9): `records` are the capture
    /// sides' record rings the driver made, each with the device it reads.
    /// They are drained at every [`status`](ControlSink::status) and at
    /// [`finish`](LiveRecorder::finish), which records one input per source
    /// of version 0's plan, a source without a record as read 0 (the run
    /// captured nothing for it). Without it, a session of a plan with
    /// sources records no input and replays only ideally.
    /// A recorder without history keeps none: the records are dropped.
    pub fn with_inputs(mut self, records: Vec<(InputRecord, Option<InputDevice>)>) -> LiveRecorder {
        self.set_inputs(records);
        self
    }

    /// [`with_inputs`](LiveRecorder::with_inputs) on a recorder held by
    /// reference, before the run's first status.
    pub fn set_inputs(&mut self, records: Vec<(InputRecord, Option<InputDevice>)>) {
        if self.recorder.keeps_history() {
            self.inputs = Some(InputHistory::new(records));
        }
    }

    /// Records delivered results with their data (`--record-boundary-data`):
    /// run the engine with `record_boundary_data` and a boundary-data queue.
    pub fn with_boundary_data(mut self) -> LiveRecorder {
        self.record_data = true;
        self
    }

    /// The plan to swap to `project`, its `version` set to the session version
    /// it will be recorded as. Pass it to
    /// [`Controller::swap`](signal_engine::Controller::swap); if the Controller
    /// refuses it, call [`swap_not_sent`](LiveRecorder::swap_not_sent).
    pub fn swap_plan(&mut self, project: Project) -> Result<ExecutionPlan, SessionError> {
        let mut plan = project
            .plan(&self.registry)
            .map_err(SessionError::Invalid)?
            .plan;
        plan.version = self.recorder.next_version() + self.swaps.len() as u64;
        self.swaps.insert(plan.version, project);
        Ok(plan)
    }

    /// Forgets the last [`swap_plan`](LiveRecorder::swap_plan), which was not
    /// sent.
    pub fn swap_not_sent(&mut self) {
        self.swaps.pop_last();
    }

    /// Commands the recorder refused, with the reason: the engine discarded
    /// them, or a swap was refused at its commit. Without history, only the
    /// last [`REFUSED_KEPT`] are kept.
    pub fn refused(&self) -> &[String] {
        &self.refused
    }

    /// How many entries it holds (versions, commands, boundary records,
    /// refusals, swaps and reports waiting): with a recorder
    /// [`without_history`](SessionRecorder::without_history) it stays
    /// bounded by what is in flight, however long the run.
    pub fn retained(&self) -> usize {
        self.recorder.retained()
            + self.records.len()
            + self.refused.len()
            + self.swaps.len()
            + self.pending.len()
    }

    /// A refusal noted ([`refused`](LiveRecorder::refused)).
    fn refuse(&mut self, reason: String) {
        if !self.recorder.keeps_history() && self.refused.len() >= REFUSED_KEPT {
            self.refused.remove(0);
        }
        self.refused.push(reason);
    }

    /// Reports not yet recorded: their frame has not been passed.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// The recorder.
    pub fn recorder(&self) -> &SessionRecorder {
        &self.recorder
    }

    /// Ends the recording when the driver has stopped: the last
    /// [`frontier`](ControlSink::frontier), with the Runner's own next frame,
    /// then [`set_end`](SessionRecorder::set_end) at that frame, so replay
    /// renders exactly the frames the run played. For a run with latent
    /// modules it also records the boundary outcomes, complete only if a
    /// runner status of `next_frame` arrived (poll once more after the driver
    /// stops, or pass the stopped Runner's own status to
    /// [`status`](ControlSink::status)) and its counts equal what was
    /// received, with no record or data dropped.
    pub fn finish(&mut self, next_frame: Frame) -> Result<(), SessionError> {
        self.frontier(next_frame);
        if self.recorder.latent() {
            let boundaries = self.boundaries(next_frame);
            self.recorder.set_boundaries(boundaries);
        }
        if let Some(history) = self.inputs.take()
            && let Some((_, plan, _)) = self.recorder.versions.first()
        {
            let sources = plan_sources(plan);
            self.recorder
                .set_inputs(history.finish(&sources, next_frame.0));
        }
        self.recorder.set_end(next_frame.0)
    }

    /// The boundary outcomes received, and whether they are all of the run's
    /// until `next_frame`.
    pub(super) fn boundaries(&self, next_frame: Frame) -> Boundaries {
        let count = |missed: bool| {
            self.records
                .iter()
                .filter(|r| matches!(r.outcome, BoundaryKind::Missed(_)) == missed)
                .count() as u64
        };
        let (delivered, missed) = (count(false), count(true));
        let mut lost = None;
        let reason = match self.status {
            None => Some("no runner status reached the recorder".to_owned()),
            Some(status) if status.next_frame != next_frame => Some(format!(
                "the last runner status that reached the recorder is of frame {}, not of the end, frame {}",
                status.next_frame.0, next_frame.0
            )),
            Some(status) => {
                let expected = status.delivered_results.saturating_add(status.late_results);
                lost = Some(expected.saturating_sub(delivered.saturating_add(missed)));
                let dropped = status
                    .log_overflows
                    .saturating_add(status.engine_log_overflows);
                if status.delivered_results != delivered || status.late_results != missed {
                    Some(format!(
                        "the run had {} delivered and {} missed results; {delivered} and {missed} were recorded",
                        status.delivered_results, status.late_results
                    ))
                } else if dropped > 0 {
                    Some(format!("{dropped} log records were dropped (a full queue)"))
                } else if self.record_data
                    && status
                        .boundary_data_overflows
                        .saturating_add(self.data_lost)
                        > 0
                {
                    Some(format!(
                        "the data of {} delivered results was dropped (a full queue)",
                        status.boundary_data_overflows.max(self.data_lost)
                    ))
                } else {
                    None
                }
            }
        };
        Boundaries {
            complete: reason.is_none(),
            data: self.record_data,
            delivered,
            missed,
            lost: lost.filter(|_| reason.is_some()),
            reason,
            records: self.records.clone(),
        }
    }

    /// The recorder, to [`write`](SessionRecorder::write) the session.
    pub fn into_recorder(self) -> SessionRecorder {
        self.recorder
    }

    pub(super) fn record(&mut self, applied: Applied, frame: Frame, id: u64) {
        let result = match applied {
            Applied::Swap { plan_version } => match self.swaps.remove(&plan_version) {
                Some(project) if plan_version == self.recorder.next_version() => self
                    .recorder
                    .applied_swap_as(frame, id, &project, &self.registry)
                    .map(|_| ()),
                _ => Err(SessionError::Refused(format!(
                    "a swap to plan version {plan_version} that this recorder did not plan next"
                ))),
            },
            Applied::Edit(edit) => self.recorder.applied_edit(edit),
            Applied::Event(event) => self.recorder.applied_event(&event),
        };
        if let Err(error) = result {
            self.refuse(format!("command {id} at frame {}: {error}", frame.0));
        }
    }
}

impl ControlSink for LiveRecorder {
    fn report(&mut self, report: &Report, command: &SentCommand) {
        let frame = report.frame;
        if report.outcome == Outcome::Refused {
            if let SentCommand::Swap { plan_version } = command {
                self.swaps.remove(plan_version);
            }
            self.refuse(format!(
                "command {} was refused by the engine at frame {}",
                report.id, frame.0
            ));
            return;
        }
        let (class, applied) = match command {
            SentCommand::Swap { plan_version } => (
                0,
                Applied::Swap {
                    plan_version: *plan_version,
                },
            ),
            SentCommand::Suspend(address) | SentCommand::Resume(address) => {
                let kind = match command {
                    SentCommand::Suspend(_) => EditKind::Suspend,
                    _ => EditKind::Resume,
                };
                let edit = PendingEdit {
                    kind,
                    address: address.clone(),
                    frame,
                    seq: report.id,
                };
                (1, Applied::Edit(edit))
            }
            SentCommand::Event(event) => {
                let event = ExternalEvent {
                    frame,
                    ..event.clone()
                };
                (2, Applied::Event(event))
            }
        };
        self.pending.insert((frame, class, report.id), applied);
    }

    fn status(&mut self, status: &RunnerStatus) {
        if let Some(history) = self.inputs.as_mut() {
            history.drain();
        }
        if self
            .status
            .is_none_or(|known| status.next_frame >= known.next_frame)
        {
            self.status = Some(*status);
        }
    }

    fn boundary(&mut self, line: BoundaryLine<'_>) {
        let outcome = match line.outcome {
            BoundaryOutcome::Missed { cause } => BoundaryKind::Missed(cause),
            BoundaryOutcome::Delivered {
                data,
                data_lost,
                fnv1a64,
            } => {
                if data_lost {
                    self.data_lost = self.data_lost.saturating_add(1);
                }
                BoundaryKind::Delivered {
                    words: data.filter(|_| self.record_data).map(<[f32]>::to_vec),
                    fnv1a64: Some(fnv1a64),
                }
            }
        };
        // Recorded for the session only: a run without history keeps none.
        if self.recorder.keeps_history() {
            self.records.push(BoundaryRecord {
                frame: line.frame,
                instance: line.address.clone(),
                outcome,
            });
        }
    }

    fn frontier(&mut self, next_frame: Frame) {
        while self
            .pending
            .first_key_value()
            .is_some_and(|((frame, _, _), _)| *frame < next_frame)
        {
            if let Some(((frame, _, id), applied)) = self.pending.pop_first() {
                self.record(applied, frame, id);
            }
        }
    }
}
