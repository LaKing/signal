//! What is pushed to a running engine: external events, edits and the
//! outcomes of latent blocks, each at its frame.

use crate::engine::EditKind;
use crate::engine::PushedEdit;
use crate::engine::Queued;
use crate::engine::ScheduledEdit;
use std::mem;

use signal_core::{Frame, InstanceAddress};

use super::Engine;
use super::config::{
    EditFull, ExternalEvent, ExternalFull, PushedBoundary, Scripted, StagedBoundary,
};
use super::guard::*;
use crate::error::EngineError;
use crate::pool::Pool;

impl Engine {
    /// Suspends `instance` from `frame` on (ADR 0016 §1a): its time stops until a
    /// [`resume`](crate::Engine::resume). Call it before the frame runs; it may allocate.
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
    /// [`input_discards`](crate::Engine::input_discards), not logged. Sequence numbers
    /// must be unique across the up-front list and pushed events.
    ///
    /// A full queue hands the event back. Used events stay in the queue until
    /// [`reclaim_externals`](crate::Engine::reclaim_externals).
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
    /// counted in [`input_discards`](crate::Engine::input_discards).
    pub fn push_suspend(
        &mut self,
        instance: InstanceAddress,
        frame: Frame,
    ) -> Result<(), EditFull> {
        self.push_edit(instance, frame, EditKind::Suspend)
    }

    /// Queues a resume of `instance`; see [`push_suspend`](crate::Engine::push_suspend).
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
    /// [`scripted_boundaries`](crate::EngineConfig::scripted_boundaries)): queues the
    /// recorded outcome of `instance`'s due block at `frame`. Push them in
    /// frame order, before the block that holds their frame runs. The
    /// instance is resolved against the plan running then; an outcome that
    /// meets no due frame is counted in
    /// [`boundary_mismatches`](crate::Engine::boundary_mismatches). A full queue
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
    pub(super) fn stage_boundaries(&mut self, start: Frame, frames: usize) {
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

    /// The earliest frame after [`next_frame`](crate::Engine::next_frame) at which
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
    pub(super) fn next_edit_after(&self, frame: Frame) -> Option<Frame> {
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
    pub(super) fn apply_edits(&mut self, frame: Frame) {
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
    pub(super) fn stage_externals(&mut self, start: Frame, frames: usize) {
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
    pub(super) fn eligible(&self) -> usize {
        let workers = self.pool.as_ref().map_or(0, Pool::workers);
        if self.config.schedule.plan_budget {
            workers.min(self.plan.tasks.budget.saturating_sub(1))
        } else {
            workers
        }
    }
}
