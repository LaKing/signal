//! Where a call's events and inputs are read from: a claimed view's window, or
//! the whole plan's rows.

use super::*;

/// An instance's own rows of one per-frame block buffer: its `p`-th port at
/// block frame `f`. A view's [`Window`] on a task, or the plan's buffer
/// itself ([`PlanRows`]) in a segment on the calling thread alone.
pub(super) trait Own {
    fn get(&self, p: usize, f: usize) -> Option<f64>;
    fn set(&mut self, p: usize, f: usize, value: f64);
    fn frames(&self, p: usize, frames: (usize, usize)) -> Option<&[f64]>;
    fn frames_mut(&mut self, p: usize, frames: (usize, usize)) -> Option<&mut [f64]>;
}

impl Own for Window<'_> {
    #[inline(always)]
    fn get(&self, p: usize, f: usize) -> Option<f64> {
        Window::get(self, p, f)
    }
    #[inline(always)]
    fn set(&mut self, p: usize, f: usize, value: f64) {
        Window::set(self, p, f, value);
    }
    #[inline(always)]
    fn frames(&self, p: usize, frames: (usize, usize)) -> Option<&[f64]> {
        Window::frames(self, p, frames)
    }
    #[inline(always)]
    fn frames_mut(&mut self, p: usize, frames: (usize, usize)) -> Option<&mut [f64]> {
        Window::frames_mut(self, p, frames)
    }
}

impl<W: Own> Own for &mut W {
    #[inline(always)]
    fn get(&self, p: usize, f: usize) -> Option<f64> {
        (**self).get(p, f)
    }
    #[inline(always)]
    fn set(&mut self, p: usize, f: usize, value: f64) {
        (**self).set(p, f, value);
    }
    #[inline(always)]
    fn frames(&self, p: usize, frames: (usize, usize)) -> Option<&[f64]> {
        (**self).frames(p, frames)
    }
    #[inline(always)]
    fn frames_mut(&mut self, p: usize, frames: (usize, usize)) -> Option<&mut [f64]> {
        (**self).frames_mut(p, frames)
    }
}

/// An instance's rows of a buffer of the whole plan (stride `k`), from row
/// `first`: what a sequential segment indexes, as M2.6-1 did.
pub(super) struct PlanRows<'b> {
    pub(super) rows: &'b mut [f64],
    pub(super) first: usize,
    pub(super) k: usize,
}

impl Own for PlanRows<'_> {
    #[inline(always)]
    fn get(&self, p: usize, f: usize) -> Option<f64> {
        self.rows.get((self.first + p) * self.k + f).copied()
    }
    #[inline(always)]
    fn set(&mut self, p: usize, f: usize, value: f64) {
        if let Some(x) = self.rows.get_mut((self.first + p) * self.k + f) {
            *x = value;
        }
    }
    #[inline(always)]
    fn frames(&self, p: usize, (a, b): (usize, usize)) -> Option<&[f64]> {
        let row = (self.first + p) * self.k;
        self.rows.get(row + a..row + b)
    }
    #[inline(always)]
    fn frames_mut(&mut self, p: usize, (a, b): (usize, usize)) -> Option<&mut [f64]> {
        let row = (self.first + p) * self.k;
        self.rows.get_mut(row + a..row + b)
    }
}

/// Where a call reads the outputs of its signal sources: output `o` at block
/// frames `a..b`, handed to `read` (`None` if it cannot be read).
pub(super) trait Sources {
    fn read<T>(
        &self,
        o: usize,
        frames: (usize, usize),
        read: impl FnOnce(Option<&[f64]>) -> T,
    ) -> T;
}

/// A view's sources: other instances' outputs through its reader, its own
/// (a state-output instance reading itself) in its window; `own` are its
/// output indices.
pub(super) struct ViewSources<'v, 't> {
    pub(super) reader: &'v Reader<'t, f64>,
    pub(super) window: &'v Window<'t>,
    pub(super) own: Span<usize>,
}

impl Sources for ViewSources<'_, '_> {
    #[inline(always)]
    fn read<T>(
        &self,
        o: usize,
        frames: (usize, usize),
        read: impl FnOnce(Option<&[f64]>) -> T,
    ) -> T {
        if self.own.contains(&o) {
            read(self.window.frames(o - self.own.start, frames))
        } else {
            let row = self.reader.frames(o, frames);
            read(row.as_deref())
        }
    }
}

/// A sequential segment's sources: every output row of the plan, stride `k`.
pub(super) struct PlanSources<'v> {
    pub(super) rows: &'v [f64],
    pub(super) k: usize,
}

impl Sources for PlanSources<'_> {
    #[inline(always)]
    fn read<T>(
        &self,
        o: usize,
        (a, b): (usize, usize),
        read: impl FnOnce(Option<&[f64]>) -> T,
    ) -> T {
        read(self.rows.get(o * self.k + a..o * self.k + b))
    }
}

/// Where a call reads the events its sources emitted: sink `sink`'s, handed
/// to `read`; `None` if they cannot be read.
pub(super) trait Emitted {
    fn read<T>(&self, sink: usize, read: impl FnOnce(&[Event]) -> T) -> Option<T>;
}

/// A view's: other instances' sinks through its reader, its own in the view;
/// `own` are its sink indices.
pub(super) struct ViewEvents<'v, 't> {
    pub(super) reader: &'v Reader<'t, Vec<Event>>,
    pub(super) sinks: &'v [Vec<Event>],
    pub(super) own: Span<usize>,
}

impl Emitted for ViewEvents<'_, '_> {
    #[inline(always)]
    fn read<T>(&self, sink: usize, read: impl FnOnce(&[Event]) -> T) -> Option<T> {
        if self.own.contains(&sink) {
            self.sinks.get(sink - self.own.start).map(|e| read(e))
        } else {
            let row = self.reader.row(sink)?;
            row.first().map(|e| read(e))
        }
    }
}

/// A sequential segment's: every sink of the plan.
impl Emitted for &[Vec<Event>] {
    #[inline(always)]
    fn read<T>(&self, sink: usize, read: impl FnOnce(&[Event]) -> T) -> Option<T> {
        self.get(sink).map(|e| read(e))
    }
}

/// The canonical-order sum of `scale ·` each source in `sources` (output
/// index, scale) over block frames `a..b`, from +0 (§3), into `to`. One frame
/// is folded in a register; more are summed one source at a time, which does
/// each frame's additions in the same order, so the results are the same.
/// Both kinds of segment sum here, so they sum alike.
#[inline(always)]
pub(super) fn sum_sources(
    to: &mut [f64],
    sources: &[(usize, f64)],
    from: &impl Sources,
    (a, b): (usize, usize),
) {
    if let [total] = to {
        let mut sum = 0.0;
        for &(o, scale) in sources {
            let x = from.read(o, (a, a + 1), |row| row.and_then(|r| r.first().copied()));
            sum += scale * x.unwrap_or(0.0);
        }
        *total = sum;
        return;
    }
    to.fill(0.0);
    for &(o, scale) in sources {
        from.read(o, (a, b), |row| add_source(to, row, scale));
    }
}

/// Adds `scale ·` source row `from` to `to`, frame by frame: the canonical
/// sum, one source at a time (each frame's additions keep their order).
pub(super) fn add_source(to: &mut [f64], from: Option<&[f64]>, scale: f64) {
    match from {
        Some(from) => {
            for (total, &x) in to.iter_mut().zip(from) {
                *total += scale * x;
            }
        }
        None => {
            for total in to.iter_mut() {
                *total += scale * 0.0;
            }
        }
    }
}

/// Computes an instance's inputs for frames `a..b` of the block, frame by
/// frame, once they are final: signal input sums, events on event inputs
/// (at in-call offsets), and parameter bases and effective values (ADR
/// 0016 §3, §4, §4a; §1a when suspended). Returns how the instance takes
/// part in these frames.
pub(super) fn gather<R: Own, S: Sources, E: Emitted>(
    fx: &Fixed<'_>,
    g: &mut Gather<'_, R, S, E>,
    a: usize,
    b: usize,
) -> Mode {
    let mode = g.slot.mode();
    let (signal_in, event_in, params) = (
        g.slot.signal_in.clone(),
        g.slot.event_in.clone(),
        g.slot.params.clone(),
    );

    // Signal inputs: the canonical-order sum of scale · source, from +0
    // (computed even when the instance is not called: a sink's inputs are
    // what the drivers hand to their output). Adding one source at a time over
    // the frames does each frame's additions in the same order.
    for (p, s) in signal_in.enumerate() {
        let from = fx.signal_sources.get(s).map_or(&[][..], Vec::as_slice);
        let Some(row) = g.signal_in.frames_mut(p, (a, b)) else {
            continue;
        };
        // Asleep, no member reads its inputs (ADR 0044 §11): +0.
        if mode == Mode::Asleep {
            row.fill(0.0);
        } else {
            sum_sources(row, from, &g.sources, (a, b));
        }
    }

    let mut discards = 0u64;

    // Event inputs: external events by sequence, then module events by
    // source port address, each source in emission order (ADR 0016 §3).
    let slot = &mut *g.slot;
    slot.events.clear();
    let inputs = fx.event_inputs.get(event_in).unwrap_or(&[]);
    for (input, end) in inputs.iter().zip(slot.ends.iter_mut()) {
        let target = input.port;
        for f in a..b {
            for staged in staged_at(fx.staged, target, f) {
                let source = LogSource::External {
                    sequence: staged.sequence,
                };
                let to = (target, a, f, staged.payload, source);
                deliver(fx, &mut slot.events, g.out, &mut discards, mode, to);
            }
            for source in &input.sources {
                let from = LogSource::Port(source.port);
                g.events.read(source.sink, |events| {
                    for event in at_frame(events, f) {
                        for _ in 0..source.copies {
                            let to = (target, a, f, event.payload, from);
                            deliver(fx, &mut slot.events, g.out, &mut discards, mode, to);
                        }
                    }
                });
            }
        }
        *end = slot.events.len();
    }

    // Parameters, frame by frame: advance, then events in canonical order,
    // then the effective value (§4a, §4). While suspended, events act on
    // the base only, and the effective value stays.
    for (q, j) in params.enumerate() {
        let Some(param) = g.params.get_mut(q) else {
            continue;
        };
        let target = param.port;
        // Asleep with nothing to apply or advance: the value holds.
        if mode == Mode::Asleep
            && param.base.is_steady()
            && param.events.is_empty()
            && staged_in(fx.staged, target, (a, b)).is_empty()
        {
            // Its last frame only: what the accessors and the next call's
            // hold read (no member reads it while asleep, and only a sink's
            // parameters are read frame by frame, `parameter_at_frame`).
            let value = previous(fx.param_values, &g.param_rows, (j, q), a);
            g.param_rows.set(q, b - 1, value);
            continue;
        }
        if mode == Mode::Running
            && !param.modulation.is_empty()
            && let Some(modulation) = g.lane.modulation.get_mut(a..b)
        {
            sum_sources(modulation, &param.modulation, &g.sources, (a, b));
        }
        for f in a..b {
            // Asleep, parameters keep time (ADR 0044 §11).
            if matches!(mode, Mode::Running | Mode::Asleep) {
                param.base.advance();
            }
            for staged in staged_at(fx.staged, target, f) {
                let source = LogSource::External {
                    sequence: staged.sequence,
                };
                let to = (target, f, staged.payload, source);
                apply(
                    fx,
                    (&mut param.base, &mut param.held_modulation),
                    g.out,
                    &mut discards,
                    mode,
                    to,
                );
            }
            for source in &param.events {
                let from = LogSource::Port(source.port);
                g.events.read(source.sink, |events| {
                    for event in at_frame(events, f) {
                        for _ in 0..source.copies {
                            let to = (target, f, event.payload, from);
                            apply(
                                fx,
                                (&mut param.base, &mut param.held_modulation),
                                g.out,
                                &mut discards,
                                mode,
                                to,
                            );
                        }
                    }
                });
            }
            let value = if mode == Mode::Running {
                let modulation = if param.modulation.is_empty() {
                    param.held_modulation
                } else {
                    g.lane.modulation.get(f).copied()
                };
                effective(param.base.value(), modulation, param.combine, param.range)
            } else {
                previous(fx.param_values, &g.param_rows, (j, q), f)
            };
            g.param_rows.set(q, f, value);
        }
    }

    if discards > 0 {
        g.slot.discards = g.slot.discards.saturating_add(discards);
        if mode == Mode::Suspended {
            g.slot.suspension_discards = g.slot.suspension_discards.saturating_add(discards);
        }
    }
    mode
}

/// A source's events at block frame `f`, in emission order: its kept
/// events are in frame order ([`keep_events`]), so they are found by
/// binary search, not by a scan of every event at every frame (review
/// 2026-11-01: quadratic in the frames per call).
#[inline(always)]
pub(super) fn at_frame(events: &[Event], f: usize) -> impl Iterator<Item = &Event> {
    let start = events.partition_point(|e| (e.offset as usize) < f);
    events
        .get(start..)
        .unwrap_or(&[])
        .iter()
        .take_while(move |e| e.offset as usize == f)
}
