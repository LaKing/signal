//! What an engine tells of itself, read between blocks.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use signal_core::{Frame, InstanceAddress, PortAddress, Reproducibility};

#[cfg(feature = "test-hooks")]
use super::Injection;
use super::config::EngineConfig;
use super::{Engine, InputDiscards, ParameterValue, Role, ScheduleStats, Slot};
use crate::log::{EngineFailure, InstanceId, LogLine, LogRecord, PortId};
use crate::manifest::SameMachine;
use crate::pool::{Pool, Workers};
use crate::realtime::HangProbe;
#[cfg(feature = "test-hooks")]
use crate::shared::{Armed, HookPoint, Refuse};
use crate::sink::Sink;
use crate::source::Source;
use crate::wake::WakeStats;

impl Engine {
    /// The plan version: 0 for the plan of [`new`](Engine::new), plus one per
    /// committed swap.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Runs the next frame: [`run_block(1)`](Engine::run_block).
    pub fn run_frame(&mut self) {
        self.run_block(1);
    }

    /// The last frame's values: block frame `f`'s outputs, signal inputs and
    /// effective parameter values, what edits, swaps and the accessors read.
    pub(super) fn refresh_last(&mut self, f: usize) {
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

    pub(super) fn role(&self, port: &PortAddress) -> Option<Role> {
        Some(self.plan.role_of(port)?.1)
    }

    pub(super) fn slot(&self, instance: &InstanceAddress) -> Option<&Slot> {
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
