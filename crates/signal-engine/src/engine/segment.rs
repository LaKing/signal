//! One segment of frames run, by the caller or by the workers.

use std::mem;
use std::sync::atomic::Ordering;
use std::time::Instant;

use super::guard::*;
use super::run::{Fixed, run_unit};
use super::whole::*;
use super::{BoundaryCounts, Engine, first_of, task_spare};
use crate::log::{FailureReason, LogRecord};
use crate::shared::{Access, Job, caught};

impl Engine {
    /// Whether a segment of `frames` frames runs on the workers: the plan
    /// may use a worker (`eligible`) and has two tasks or more, the segment
    /// is long and costly enough (`Schedule`), and every task's log has room
    /// for its staged external events. Otherwise the calling thread runs it
    /// alone, with the same result.
    pub(super) fn parallel(&mut self, frames: usize) -> bool {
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
    pub(super) fn run_segment(&mut self, a: usize, b: usize) -> Option<FailureReason> {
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
}
