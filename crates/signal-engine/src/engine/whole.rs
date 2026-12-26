//! The same phases over a whole plan on one thread: no views to claim, the
//! outputs written where they stand.

use super::*;

/// The plan's buffers for a segment on the calling thread alone (ADR 0019
/// §2, M2.6-2): taken whole once per segment and indexed by instance as
/// M2.6-1 did, without views, readers or claims. The bodies ([`gather`],
/// [`commit`], the fades) are the views' own; only how an instance's parts
/// are reached differs.
pub(super) struct Whole<'p> {
    pub(super) k: usize,
    pub(super) slots: &'p mut [Slot],
    pub(super) primitives: &'p mut [Option<Primitive>],
    pub(super) params: &'p mut [Param],
    pub(super) outputs: &'p mut [f64],
    pub(super) held: &'p mut [f64],
    pub(super) signal_in: &'p mut [f64],
    pub(super) param_rows: &'p mut [f64],
    pub(super) sinks: &'p mut [EventSink],
    pub(super) emitted: &'p mut [Vec<Event>],
    pub(super) lane: &'p mut Lane,
    pub(super) out: &'p mut Out,
    /// An instance's parts were not in the buffers ([`has`](Whole::has)): a
    /// broken invariant, which stops the engine (`docs/semantics.md` §14).
    pub(super) refused: bool,
    /// Test hooks only: the instance whose parts are refused.
    #[cfg(feature = "test-hooks")]
    pub(super) refuse_view: Option<usize>,
}

impl Whole<'_> {
    /// Whether instance `i`'s parts are all in the plan's buffers, as they
    /// are in a correct run; otherwise a refusal, as a view's would be.
    #[inline(always)]
    pub(super) fn has(&mut self, i: usize) -> bool {
        let k = self.k;
        let has = self.slots.get(i).is_some_and(|s| {
            s.params.end <= self.params.len()
                && s.signal_out.end <= self.held.len()
                && s.event_out.end <= self.sinks.len().min(self.emitted.len())
                && s.signal_out.end.saturating_mul(k) <= self.outputs.len()
                && s.signal_in.end.saturating_mul(k) <= self.signal_in.len()
                && s.params.end.saturating_mul(k) <= self.param_rows.len()
        });
        #[cfg(feature = "test-hooks")]
        let has = has && self.refuse_view != Some(i);
        if !has {
            self.refused = true;
        }
        has
    }

    /// Instance `i`'s parts for [`gather`].
    #[inline(always)]
    pub(super) fn gathering(
        &mut self,
        i: usize,
    ) -> Option<Gather<'_, PlanRows<'_>, PlanSources<'_>, &[Vec<Event>]>> {
        let k = self.k;
        let slot = self.slots.get_mut(i)?;
        let (signal_in, params) = (slot.signal_in.start, slot.params.clone());
        Some(Gather {
            params: self.params.get_mut(params.clone())?,
            slot,
            signal_in: PlanRows {
                rows: &mut *self.signal_in,
                first: signal_in,
                k,
            },
            param_rows: PlanRows {
                rows: &mut *self.param_rows,
                first: params.start,
                k,
            },
            lane: &mut *self.lane,
            out: &mut *self.out,
            sources: PlanSources {
                rows: &*self.outputs,
                k,
            },
            events: &*self.emitted,
        })
    }

    /// Instance `i`'s parts for the rest of a call.
    #[inline(always)]
    pub(super) fn running(&mut self, i: usize) -> Option<Run<'_, PlanRows<'_>>> {
        let slot = self.slots.get_mut(i)?;
        let (out, events) = (slot.signal_out.clone(), slot.event_out.clone());
        Some(Run {
            sinks: self.sinks.get_mut(events.clone())?,
            emitted: self.emitted.get_mut(events)?,
            held: self.held.get_mut(out.clone())?,
            slot,
            lane: &mut *self.lane,
            outputs: PlanRows {
                rows: &mut *self.outputs,
                first: out.start,
                k: self.k,
            },
            out: &mut *self.out,
        })
    }

    /// Copies instance `i`'s inputs for frames `a..a + len` into the lane.
    #[inline(always)]
    pub(super) fn load_call(&mut self, i: usize, a: usize, len: usize) {
        let Some(slot) = self.slots.get(i) else {
            return;
        };
        let k = self.k;
        let signal_in = PlanRows {
            rows: &mut *self.signal_in,
            first: slot.signal_in.start,
            k,
        };
        let param_rows = PlanRows {
            rows: &mut *self.param_rows,
            first: slot.params.start,
            k,
        };
        let ports = (slot.signal_in.len(), slot.params.len());
        load_call(self.lane, (&signal_in, &param_rows), ports, a, len);
    }

    /// Copies instance `i`'s inputs at its `ticks` ticks from `t1` (one
    /// every `d` frames) into the lane ([`load_ticks`]).
    pub(super) fn load_ticks(&mut self, i: usize, ticks: (usize, u64, usize)) {
        let Some(slot) = self.slots.get(i) else {
            return;
        };
        let k = self.k;
        let signal_in = PlanRows {
            rows: &mut *self.signal_in,
            first: slot.signal_in.start,
            k,
        };
        let param_rows = PlanRows {
            rows: &mut *self.param_rows,
            first: slot.params.start,
            k,
        };
        let ports = (slot.signal_in.len(), slot.params.len());
        load_ticks(self.lane, (&signal_in, &param_rows), ports, ticks);
    }

    /// The fault guard after instance `i`'s call over `a..b` faulted.
    pub(super) fn mute(
        &mut self,
        fx: &Fixed<'_>,
        i: usize,
        (a, b): (usize, usize),
        rollback: bool,
        fault: (usize, PortId, FaultReason),
    ) {
        if let Some(mut g) = self.gathering(i) {
            mute(fx, &mut g, i, (a, b), rollback, fault);
        }
        if let Some(mut r) = self.running(i) {
            for f in fault.0..b {
                fade_muted(fx, &mut r, f);
            }
        }
    }
}

/// [`run_unit`] for a sequential segment.
pub(super) fn whole_unit(fx: &Fixed<'_>, w: &mut Whole<'_>, u: usize) {
    match fx.units.order.get(u) {
        Some(Unit::Group { group, inner }) => run_group(fx, w, *group, inner.clone()),
        Some(unit) => whole_inner(fx, w, unit, fx.a, fx.b),
        None => {}
    }
}

/// [`run_inner`] for a sequential segment.
pub(super) fn whole_inner(fx: &Fixed<'_>, w: &mut Whole<'_>, unit: &Unit, a: usize, b: usize) {
    match unit {
        &Unit::Direct(i) => whole_direct(fx, w, i, a, b),
        &Unit::State(i) => {
            for f in a..b {
                whole_emit(fx, w, i, f);
                whole_absorb(fx, w, i, f);
            }
        }
        Unit::Cycle {
            state_outputs,
            direct,
        } => {
            let member = |m: usize| fx.units.members.get(m).copied();
            for f in a..b {
                for i in state_outputs.clone().filter_map(member) {
                    whole_emit(fx, w, i, f);
                }
                for i in direct.clone().filter_map(member) {
                    whole_direct(fx, w, i, f, f + 1);
                }
                for i in state_outputs.clone().filter_map(member) {
                    whole_absorb(fx, w, i, f);
                }
            }
        }
        Unit::Group { .. } => {}
    }
}

impl GroupIo for Whole<'_> {
    fn run(&mut self, fx: &Fixed<'_>, unit: &Unit, a: usize, b: usize) {
        whole_inner(fx, self, unit, a, b);
    }

    fn sleep(&mut self, fx: &Fixed<'_>, i: usize, a: usize, b: usize) -> bool {
        if !self.has(i) {
            return false;
        }
        let (mode, rested) = {
            let Some(mut g) = self.gathering(i) else {
                return false;
            };
            g.slot.asleep = true;
            let mode = gather(fx, &mut g, a, b);
            g.slot.asleep = false;
            (mode, at_rest(g.slot, g.params))
        };
        if let Some(mut r) = self.running(i) {
            asleep(fx, &mut r, mode, a, b);
        }
        rested
    }

    fn rest(&mut self, fx: &Fixed<'_>, i: usize, last: usize) {
        if !self.has(i) {
            return;
        }
        if let Some(mut g) = self.gathering(i) {
            rest_rows(fx, &mut g, last);
        }
        if let Some(mut r) = self.running(i) {
            rest_outputs(fx, &mut r);
        }
    }

    fn rows(
        &mut self,
        _via: usize,
        o: usize,
        (a, b): (usize, usize),
        find: impl FnOnce(&[f64]) -> Option<usize>,
    ) -> Option<usize> {
        let row = o.checked_mul(self.k)?;
        self.outputs.get(row + a..row + b).and_then(find)
    }

    fn events(
        &mut self,
        _view: usize,
        sink: usize,
        _frames: (usize, usize),
        find: impl FnOnce(&[Event]) -> Option<usize>,
    ) -> Option<usize> {
        self.emitted.get(sink).and_then(|e| find(e))
    }
}

/// [`run_direct`] for a sequential segment.
pub(super) fn whole_direct(fx: &Fixed<'_>, w: &mut Whole<'_>, i: usize, a: usize, b: usize) {
    if !w.has(i) {
        return;
    }
    if w.slots.get(i).is_some_and(|s| s.divisor > 1) {
        whole_divided(fx, w, i, a, b);
        return;
    }
    let len = b - a;
    let rollback = len > 1 && w.slots.get(i).is_some_and(|s| s.mode() == Mode::Running);
    let mode = {
        let Some(mut g) = w.gathering(i) else {
            return;
        };
        if rollback {
            save(&mut g);
        }
        gather(fx, &mut g, a, b)
    };
    match mode {
        Mode::Running => {
            w.load_call(i, a, len);
            let Some(slot) = w.slots.get_mut(i) else {
                return;
            };
            load_external(fx, slot, w.lane, a, len);
            let sinks = w.sinks.get_mut(slot.event_out.clone()).unwrap_or(&mut []);
            for sink in sinks.iter_mut() {
                sink.start_call(len);
            }
            let completed = match w.primitives.get_mut(i) {
                Some(Some(Primitive::Direct(module))) => {
                    let lane = &mut *w.lane;
                    guarded(fx.hang, (0, i), || {
                        process(module.as_mut(), (slot, lane, sinks), len);
                    })
                }
                _ => true,
            };
            if !completed {
                let Some(mut r) = w.running(i) else {
                    return;
                };
                let fault = panicked(fx, &mut r, a);
                w.mute(fx, i, (a, b), rollback, fault);
                return;
            }
            let fault = {
                let Some(mut r) = w.running(i) else {
                    return;
                };
                let fault = commit(fx, &mut r, a, b);
                keep_events(&mut r, a, b, fault.map(|(n, _, _)| n));
                fault
            };
            if let Some(fault) = fault {
                w.mute(fx, i, (a, b), rollback, fault);
            }
        }
        Mode::Suspended | Mode::Asleep => {
            if let Some(mut r) = w.running(i) {
                for f in a..b {
                    fade_suspended(fx, &mut r, f);
                }
            }
        }
        Mode::Muted => {
            if let Some(mut r) = w.running(i) {
                for f in a..b {
                    fade_muted(fx, &mut r, f);
                }
            }
        }
    }
}

/// [`divided_direct`] for a sequential segment.
pub(super) fn whole_divided(fx: &Fixed<'_>, w: &mut Whole<'_>, i: usize, a: usize, b: usize) {
    let Some(slot) = w.slots.get(i) else {
        return;
    };
    let (d, rollback) = (slot.divisor, b - a > 1 && slot.mode() == Mode::Running);
    let mode = {
        let Some(mut g) = w.gathering(i) else {
            return;
        };
        if rollback {
            save(&mut g);
        }
        gather(fx, &mut g, a, b)
    };
    match mode {
        Mode::Running => {}
        Mode::Suspended | Mode::Asleep => {
            if let Some(mut r) = w.running(i) {
                for f in a..b {
                    fade_suspended(fx, &mut r, f);
                }
            }
            return;
        }
        Mode::Muted => {
            if let Some(mut r) = w.running(i) {
                for f in a..b {
                    fade_muted(fx, &mut r, f);
                }
            }
            return;
        }
    }
    let first = first_tick(fx, d, a, b);
    let held = first.unwrap_or(b);
    if held > a {
        let Some(mut r) = w.running(i) else {
            return;
        };
        if let Some(fault) = commit_hold(fx, &mut r, a, held) {
            w.mute(fx, i, (a, b), rollback, fault);
            return;
        }
    }
    let Some(t1) = first else {
        return;
    };
    let ticks = ticks_from(d, t1, b);
    w.load_ticks(i, (t1, d, ticks));
    let completed = match (w.slots.get_mut(i), w.primitives.get_mut(i)) {
        (Some(slot), Some(Some(Primitive::Direct(module)))) => {
            let sinks = w.sinks.get_mut(slot.event_out.clone()).unwrap_or(&mut []);
            let lane = &mut *w.lane;
            guarded(fx.hang, (0, i), || {
                process(module.as_mut(), (slot, lane, sinks), ticks);
            })
        }
        _ => true,
    };
    let Some(mut r) = w.running(i) else {
        return;
    };
    if !completed {
        let fault = panicked(fx, &mut r, t1);
        w.mute(fx, i, (a, b), rollback, fault);
        return;
    }
    expand(&mut r, (d, ticks), b - t1);
    if let Some(fault) = commit(fx, &mut r, t1, b) {
        w.mute(fx, i, (a, b), rollback, fault);
    }
}

/// [`emit`] for a sequential segment.
pub(super) fn whole_emit(fx: &Fixed<'_>, w: &mut Whole<'_>, i: usize, f: usize) {
    if !w.has(i) {
        return;
    }
    let Some(slot) = w.slots.get(i) else {
        return;
    };
    match slot.mode() {
        Mode::Running if !is_tick(fx, slot, f) => {
            let Some(mut r) = w.running(i) else {
                return;
            };
            if let Some(fault) = commit_hold(fx, &mut r, f, f + 1) {
                w.mute(fx, i, (f, f + 1), false, fault);
            }
        }
        Mode::Running => {
            let sinks = w.sinks.get_mut(slot.event_out.clone()).unwrap_or(&mut []);
            for sink in sinks.iter_mut() {
                sink.start_call(1);
            }
            let completed = match w.primitives.get_mut(i) {
                Some(Some(Primitive::StateOutput(module))) => {
                    let (lane, out) = (&mut *w.lane, &mut *w.out);
                    guarded(fx.hang, (0, i), || {
                        if slot.latent {
                            await_due(fx, module.as_mut(), slot, out, (i, f));
                        }
                        emit_call(module.as_mut(), (slot, lane, sinks));
                    })
                }
                _ => true,
            };
            if !completed {
                let Some(mut r) = w.running(i) else {
                    return;
                };
                let fault = panicked(fx, &mut r, f);
                w.mute(fx, i, (f, f + 1), false, fault);
                return;
            }
            let fault = {
                let Some(mut r) = w.running(i) else {
                    return;
                };
                let fault = commit(fx, &mut r, f, f + 1);
                keep_events(&mut r, f, f + 1, fault.map(|(n, _, _)| n));
                if fault.is_none() {
                    hold_emitted(&mut r);
                }
                fault
            };
            if let Some(fault) = fault {
                w.mute(fx, i, (f, f + 1), false, fault);
            }
        }
        Mode::Suspended | Mode::Asleep => {
            if let Some(mut r) = w.running(i) {
                fade_suspended(fx, &mut r, f);
            }
        }
        Mode::Muted => {
            if let Some(mut r) = w.running(i) {
                fade_muted(fx, &mut r, f);
            }
        }
    }
}

/// [`absorb`] for a sequential segment.
pub(super) fn whole_absorb(fx: &Fixed<'_>, w: &mut Whole<'_>, i: usize, f: usize) {
    if !w.has(i) {
        return;
    }
    let mode = {
        let Some(mut g) = w.gathering(i) else {
            return;
        };
        gather(fx, &mut g, f, f + 1)
    };
    if mode != Mode::Running || w.slots.get(i).is_some_and(|s| !is_tick(fx, s, f)) {
        return;
    }
    w.load_call(i, f, 1);
    let completed = match (w.slots.get_mut(i), w.primitives.get_mut(i)) {
        (Some(slot), Some(Some(Primitive::StateOutput(module)))) => {
            let lane = &*w.lane;
            guarded(fx.hang, (0, i), || {
                settle(fx, module.as_mut(), slot);
                absorb_call(module.as_mut(), (&mut *slot, lane));
            })
        }
        _ => true,
    };
    if let Some(slot) = w.slots.get_mut(i) {
        count_frame(slot);
    }
    if !completed && let Some(mut r) = w.running(i) {
        absorb_panicked(fx, &mut r, i, f);
    }
}
