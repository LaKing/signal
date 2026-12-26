//! The frame phases of a block: a unit's groups run in canonical order, each
//! direct call, tick, emission and settling (`docs/semantics.md` §13).

use super::*;

/// What a segment's units read and never write: the plan's structure, the
/// last frame's values, the staged external events and the segment's frames.
#[derive(Clone, Copy)]
pub(super) struct Fixed<'x> {
    pub(super) units: &'x Units,
    /// The sleep groups, their states and the boundary rows (ADR 0044 §11).
    pub(super) groups: &'x [Group],
    pub(super) group_states: &'x [GroupState],
    pub(super) boundary: &'x [bool],
    /// The sources' external rows (ADR 0038 §7) and their stride, the
    /// block capacity.
    pub(super) external: &'x [f64],
    pub(super) capacity: usize,
    pub(super) signal_sources: &'x [Vec<(usize, f64)>],
    pub(super) event_inputs: &'x [EventInput],
    pub(super) outputs: &'x [f64],
    pub(super) param_values: &'x [f64],
    pub(super) output_audio: &'x [bool],
    pub(super) output_ports: &'x [PortId],
    pub(super) sink_ports: &'x [PortId],
    pub(super) staged: &'x [Staged],
    pub(super) start: Frame,
    pub(super) fade_len: u64,
    /// Offline: wait for a latent module's due result (ADR 0019 §3).
    pub(super) wait: bool,
    /// Real time: where each lane records the instance it is calling
    /// (M2.7-9, hang detection).
    pub(super) hang: Option<&'x HangProbe>,
    /// Real time: carry delivered results with their records (M2.7-4).
    pub(super) record_data: bool,
    /// Exact replay: the block's pushed outcomes, sorted by (instance,
    /// frame), and the queue they index (M2.7-4).
    pub(super) script: Option<(&'x [StagedBoundary], &'x VecDeque<PushedBoundary>)>,
    pub(super) a: usize,
    pub(super) b: usize,
}

impl Fixed<'_> {
    pub(super) fn frame(&self, f: usize) -> Frame {
        Frame(self.start.0.saturating_add(f as u64))
    }
}

/// Unit `u` of the plan over the segment's frames: an acyclic direct
/// instance in one call, a state-output instance and a cycle frame by frame,
/// a sleep group in sub-blocks ([`run_group`]).
pub(super) fn run_unit(fx: &Fixed<'_>, access: &mut Access<'_>, u: usize) {
    match fx.units.order.get(u) {
        Some(Unit::Group { group, inner }) => run_group(fx, access, *group, inner.clone()),
        Some(unit) => run_inner(fx, access, unit, fx.a, fx.b),
        None => {}
    }
}

/// A unit that is not a group over frames `a..b`.
pub(super) fn run_inner(fx: &Fixed<'_>, access: &mut Access<'_>, unit: &Unit, a: usize, b: usize) {
    let lane = access.lane();
    match unit {
        &Unit::Direct(i) => run_direct(fx, access, i, a, b),
        &Unit::State(i) => {
            for f in a..b {
                if let Some(mut v) = access.call(i, f, f + 1) {
                    emit(fx, &mut v, (lane, i), f);
                    absorb(fx, &mut v, (lane, i), f);
                }
            }
        }
        Unit::Cycle {
            state_outputs,
            direct,
        } => {
            let member = |m: usize| fx.units.members.get(m).copied();
            for f in a..b {
                for i in state_outputs.clone().filter_map(member) {
                    if let Some(mut v) = access.call(i, f, f + 1) {
                        emit(fx, &mut v, (lane, i), f);
                    }
                }
                for i in direct.clone().filter_map(member) {
                    run_direct(fx, access, i, f, f + 1);
                }
                for i in state_outputs.clone().filter_map(member) {
                    if let Some(mut v) = access.call(i, f, f + 1) {
                        absorb(fx, &mut v, (lane, i), f);
                    }
                }
            }
        }
        Unit::Group { .. } => {}
    }
}

/// What a sleep group's unit does with its members and reads (ADR 0044
/// §11): through views ([`Access`]) or the whole plan ([`Whole`]).
pub(super) trait GroupIo {
    /// Runs one of the group's own units over frames `a..b`, awake.
    fn run(&mut self, fx: &Fixed<'_>, unit: &Unit, a: usize, b: usize);
    /// Member `i`'s frames `a..b` asleep ([`asleep`]).
    /// Returns whether it is at rest after them ([`at_rest`]).
    fn sleep(&mut self, fx: &Fixed<'_>, i: usize, a: usize, b: usize) -> bool;
    /// Member `i`'s rows over the whole block capacity as an asleep
    /// member's are ([`rest_rows`]), from its rows at block frame `last`.
    fn rest(&mut self, fx: &Fixed<'_>, i: usize, last: usize);
    /// `find` over output row `o` at frames `a..b`, read through member
    /// `via`'s view (its own row, or another instance's).
    fn rows(
        &mut self,
        via: usize,
        o: usize,
        frames: (usize, usize),
        find: impl FnOnce(&[f64]) -> Option<usize>,
    ) -> Option<usize>;
    /// `find` over the events of sink `sink`, read through member `view`'s
    /// view: the sink's owner when that is a member, else any member.
    fn events(
        &mut self,
        view: usize,
        sink: usize,
        frames: (usize, usize),
        find: impl FnOnce(&[Event]) -> Option<usize>,
    ) -> Option<usize>;
}

impl GroupIo for Access<'_> {
    fn run(&mut self, fx: &Fixed<'_>, unit: &Unit, a: usize, b: usize) {
        run_inner(fx, self, unit, a, b);
    }

    fn sleep(&mut self, fx: &Fixed<'_>, i: usize, a: usize, b: usize) -> bool {
        let Some(mut v) = self.call(i, a, b) else {
            return false;
        };
        v.slot.asleep = true;
        let mode = gather(fx, &mut gathering(&mut v), a, b);
        v.slot.asleep = false;
        asleep(fx, &mut running(&mut v), mode, a, b);
        at_rest(v.slot, v.params)
    }

    fn rest(&mut self, fx: &Fixed<'_>, i: usize, last: usize) {
        if let Some(mut v) = self.call(i, 0, fx.capacity) {
            rest_rows(fx, &mut gathering(&mut v), last);
            rest_outputs(fx, &mut running(&mut v));
        }
    }

    fn rows(
        &mut self,
        via: usize,
        o: usize,
        (a, b): (usize, usize),
        find: impl FnOnce(&[f64]) -> Option<usize>,
    ) -> Option<usize> {
        let v = self.call(via, a, b)?;
        let own = v.slot.signal_out.clone();
        if own.contains(&o) {
            v.outputs.frames(o - own.start, (a, b)).and_then(find)
        } else {
            v.sources.frames(o, (a, b)).and_then(|row| find(&row))
        }
    }

    fn events(
        &mut self,
        view: usize,
        sink: usize,
        (a, b): (usize, usize),
        find: impl FnOnce(&[Event]) -> Option<usize>,
    ) -> Option<usize> {
        let v = self.call(view, a, b)?;
        let own = v.slot.event_out.clone();
        if own.contains(&sink) {
            v.emitted.get(sink - own.start).and_then(|e| find(e))
        } else {
            let row = v.events.row(sink)?;
            row.first().and_then(|e| find(e))
        }
    }
}

/// Sleep group `g`'s unit over the segment's frames (ADR 0044 §11,
/// `docs/semantics.md` §17): asleep, from the first frame its driver is
/// 0.5 or more or an event reaches a member's event input, it wakes; awake,
/// it runs its own units in sub-blocks that end at the multiples of *R*,
/// and at a multiple after *R* quiet frames (the driver below 0.5, no
/// event, every boundary output exactly zero) it falls asleep. A split
/// changes no output, so the result is the same for every partition.
pub(super) fn run_group(fx: &Fixed<'_>, io: &mut impl GroupIo, g: usize, inner: Span<usize>) {
    let (Some(group), Some(state)) = (fx.groups.get(g), fx.group_states.get(g)) else {
        return;
    };
    let units = fx.units.inner.get(inner).unwrap_or(&[]);
    let Some(&via) = group.members.first() else {
        return;
    };
    let mut sleeping = state.asleep.load(Ordering::Relaxed);
    let mut quiet = state.quiet.load(Ordering::Relaxed);
    let mut rested = state.rested.load(Ordering::Relaxed);
    let rest = group.rest.max(1);
    let (a, b) = (fx.a, fx.b);
    let mut x = a;
    while x < b {
        if sleeping {
            let w = first_loud(fx, io, group, via, (x, b)).unwrap_or(b);
            // At rest, with nothing due for a member's parameters, its rows
            // already hold what these frames would write: no member is
            // touched (the rest is undone by a wake, an edit or a swap).
            let skip = rested && w > x && !param_due(fx, io, group, via, (x, w));
            if w > x && !skip {
                let mut restful = true;
                for &m in &group.members {
                    restful &= io.sleep(fx, m, x, w);
                }
                // From the block's first frame, the rows can be made the
                // asleep rows over the whole block once.
                rested = restful && x == 0;
                if rested {
                    for &m in &group.members {
                        io.rest(fx, m, w - 1);
                    }
                }
            }
            if w < b {
                sleeping = false;
                rested = false;
                quiet = 0;
            }
            x = w;
        } else {
            let frame = fx.frame(x).0;
            let ahead = rest - frame % rest;
            let y = usize::try_from(ahead)
                .map_or(b, |ahead| x.saturating_add(ahead))
                .min(b);
            for unit in units {
                io.run(fx, unit, x, y);
            }
            quiet = match last_loud(fx, io, group, via, (x, y)) {
                Some(l) => (y - 1 - l) as u64,
                None => quiet.saturating_add((y - x) as u64),
            };
            if fx.frame(y).0.is_multiple_of(rest) && quiet >= rest {
                sleeping = true;
            }
            x = y;
        }
    }
    state.asleep.store(sleeping, Ordering::Relaxed);
    state.quiet.store(quiet, Ordering::Relaxed);
    state.rested.store(rested, Ordering::Relaxed);
}

/// Whether an event reaches a member's parameter at block frames `a..b`
/// (staged, or from a source outside the group): its base changes.
pub(super) fn param_due(
    fx: &Fixed<'_>,
    io: &mut impl GroupIo,
    group: &Group,
    via: usize,
    (a, b): (usize, usize),
) -> bool {
    if !fx.staged.is_empty()
        && group
            .params
            .iter()
            .any(|&port| !staged_in(fx.staged, port, (a, b)).is_empty())
    {
        return true;
    }
    group.param_sources.iter().any(|&sink| {
        io.events(via, sink, (a, b), |events| {
            let i = events.partition_point(|e| (e.offset as usize) < a);
            events
                .get(i)
                .filter(|e| (e.offset as usize) < b)
                .map(|e| e.offset as usize)
        })
        .is_some()
    })
}

/// Whether an asleep member's rows stay what they are with no call: it is
/// neither suspended nor muted, no fade is in progress, and no parameter
/// ramps.
pub(super) fn at_rest(slot: &Slot, params: &[Param]) -> bool {
    slot.mode() == Mode::Running
        && slot.fade == Fade::None
        && params.iter().all(|p| p.base.is_steady())
}

/// An asleep member's input rows (+0) and parameter rows (their value at
/// block frame `last`) over the whole block capacity.
pub(super) fn rest_rows<R: Own, S, E>(fx: &Fixed<'_>, g: &mut Gather<'_, R, S, E>, last: usize) {
    let k = fx.capacity;
    for p in 0..g.slot.signal_in.len() {
        if let Some(row) = g.signal_in.frames_mut(p, (0, k)) {
            row.fill(0.0);
        }
    }
    for q in 0..g.slot.params.len() {
        let value = g.param_rows.get(q, last).unwrap_or(0.0);
        if let Some(row) = g.param_rows.frames_mut(q, (0, k)) {
            row.fill(value);
        }
    }
}

/// An asleep member's output rows over the whole block capacity: +0.0 at
/// the boundary, the others their value at block frame 0.
pub(super) fn rest_outputs<R: Own>(fx: &Fixed<'_>, r: &mut Run<'_, R>) {
    for (p, o) in r.slot.signal_out.clone().enumerate() {
        let value = if fx.boundary.get(o) == Some(&true) {
            0.0
        } else {
            r.outputs.get(p, 0).unwrap_or(0.0)
        };
        if let Some(row) = r.outputs.frames_mut(p, (0, fx.capacity)) {
            row.fill(value);
        }
    }
}

/// The first frame of `frames` at which an asleep group wakes: its driver
/// is 0.5 or more, or an event reaches a member's event input (staged, or
/// emitted by a source; members emit none while asleep).
pub(super) fn first_loud(
    fx: &Fixed<'_>,
    io: &mut impl GroupIo,
    group: &Group,
    via: usize,
    (a, b): (usize, usize),
) -> Option<usize> {
    let driver = io.rows(via, group.driver, (a, b), |row| {
        row.iter().position(|&x| x >= 0.5).map(|c| a + c)
    });
    let mut first = driver;
    for (target, sources) in &group.inputs {
        let staged = staged_in(fx.staged, *target, (a, b));
        if let Some(e) = staged.first() {
            first = Some(first.map_or(e.frame, |f| f.min(e.frame)));
        }
        for &(owner, source) in sources {
            if group.members.binary_search(&owner).is_ok() {
                continue;
            }
            let at = io.events(via, source.sink, (a, b), |events| {
                let i = events.partition_point(|e| (e.offset as usize) < a);
                events.get(i).map(|e| e.offset as usize).filter(|&f| f < b)
            });
            if let Some(at) = at {
                first = Some(first.map_or(at, |f| f.min(at)));
            }
        }
    }
    first
}

/// The last frame of `frames`, run awake, that is not quiet: the driver at
/// 0.5 or more, an event reaching a member's event input, or a boundary
/// output not exactly zero.
pub(super) fn last_loud(
    fx: &Fixed<'_>,
    io: &mut impl GroupIo,
    group: &Group,
    via: usize,
    (a, b): (usize, usize),
) -> Option<usize> {
    let mut last = io.rows(via, group.driver, (a, b), |row| {
        row.iter().rposition(|&x| x >= 0.5).map(|c| a + c)
    });
    let later = |last: &mut Option<usize>, f: Option<usize>| {
        if let Some(f) = f {
            *last = Some(last.map_or(f, |l| l.max(f)));
        }
    };
    for &(member, o) in &group.boundary {
        let f = io.rows(member, o, (a, b), |row| {
            row.iter().rposition(|&x| x != 0.0).map(|c| a + c)
        });
        later(&mut last, f);
    }
    for (target, sources) in &group.inputs {
        later(
            &mut last,
            staged_in(fx.staged, *target, (a, b))
                .last()
                .map(|e| e.frame),
        );
        for &(owner, source) in sources {
            let view = if group.members.binary_search(&owner).is_ok() {
                owner
            } else {
                via
            };
            let f = io.events(view, source.sink, (a, b), |events| {
                let i = events.partition_point(|e| (e.offset as usize) < b);
                i.checked_sub(1)
                    .and_then(|i| events.get(i))
                    .map(|e| e.offset as usize)
                    .filter(|&f| f >= a)
            });
            later(&mut last, f);
        }
    }
    last
}

/// The staged external events for `target` at block frames `a..b`.
pub(super) fn staged_in(staged: &[Staged], target: PortId, (a, b): (usize, usize)) -> &[Staged] {
    let start = staged.partition_point(|e| (e.target, e.frame) < (target.0, a));
    let end = staged.partition_point(|e| (e.target, e.frame) < (target.0, b));
    staged.get(start..end).unwrap_or(&[])
}

/// A member's frames `a..b` while its group is asleep, after their gather
/// (which kept its parameters' time): its boundary outputs read exactly
/// +0.0 and the others hold; suspended or muted, it fades as it would
/// awake (`docs/semantics.md` §17 "Suspension and sleep compose").
pub(super) fn asleep<R: Own>(fx: &Fixed<'_>, r: &mut Run<'_, R>, mode: Mode, a: usize, b: usize) {
    match mode {
        Mode::Asleep | Mode::Running => {
            for (p, o) in r.slot.signal_out.clone().enumerate() {
                let value = if fx.boundary.get(o) == Some(&true) {
                    0.0
                } else {
                    previous(fx.outputs, &r.outputs, (o, p), a)
                };
                if let Some(row) = r.outputs.frames_mut(p, (a, b)) {
                    row.fill(value);
                }
            }
        }
        Mode::Suspended => {
            for f in a..b {
                fade_suspended(fx, r, f);
            }
        }
        Mode::Muted => {
            for f in a..b {
                fade_muted(fx, r, f);
            }
        }
    }
}

/// Phase 3 for one direct instance over frames `a..b` of the block: its
/// inputs frame by frame, one `process` call, then its outputs; one view.
pub(super) fn run_direct(fx: &Fixed<'_>, access: &mut Access<'_>, i: usize, a: usize, b: usize) {
    let lane = access.lane();
    let Some(mut v) = access.call(i, a, b) else {
        return;
    };
    if v.slot.divisor > 1 {
        divided_direct(fx, &mut v, (lane, i), a, b);
        return;
    }
    let len = b - a;
    let rollback = len > 1 && v.slot.mode() == Mode::Running;
    if rollback {
        save(&mut gathering(&mut v));
    }
    match gather(fx, &mut gathering(&mut v), a, b) {
        Mode::Running => {
            let ports = (v.slot.signal_in.len(), v.slot.params.len());
            load_call(v.lane, (&v.signal_in, &v.param_rows), ports, a, len);
            load_external(fx, v.slot, v.lane, a, len);
            for sink in v.sinks.iter_mut() {
                sink.start_call(len);
            }
            let completed = match v.primitive.as_mut() {
                Some(Primitive::Direct(module)) => guarded(fx.hang, (lane, i), || {
                    process(
                        module.as_mut(),
                        (&mut *v.slot, &mut *v.lane, &mut *v.sinks),
                        len,
                    );
                }),
                _ => true,
            };
            if !completed {
                let fault = panicked(fx, &mut running(&mut v), a);
                mute(fx, &mut gathering(&mut v), i, (a, b), rollback, fault);
                let mut r = running(&mut v);
                for f in a..b {
                    fade_muted(fx, &mut r, f);
                }
                return;
            }
            let fault = commit(fx, &mut running(&mut v), a, b);
            keep_events(&mut running(&mut v), a, b, fault.map(|(n, _, _)| n));
            if let Some(fault) = fault {
                mute(fx, &mut gathering(&mut v), i, (a, b), rollback, fault);
                let mut r = running(&mut v);
                for f in fault.0..b {
                    fade_muted(fx, &mut r, f);
                }
            }
        }
        Mode::Suspended | Mode::Asleep => {
            let mut r = running(&mut v);
            for f in a..b {
                fade_suspended(fx, &mut r, f);
            }
        }
        Mode::Muted => {
            let mut r = running(&mut v);
            for f in a..b {
                fade_muted(fx, &mut r, f);
            }
        }
    }
}

/// [`run_direct`] for an instance of rate divisor *d* > 1 (M2.8-6,
/// `docs/semantics.md` §16): its inputs are gathered every frame, as for
/// *d* = 1, but `process` is called once for the segment's ticks only (from
/// its first tick `t₁`), and its outputs hold its last tick's values between
/// ticks. The rollback snapshot is taken before the gather, so a fault at a
/// tick undoes what the frames after it gathered, exactly as per frame; a
/// panic acts from `t₁`.
pub(super) fn divided_direct(
    fx: &Fixed<'_>,
    v: &mut CallView<'_>,
    (lane, i): (usize, usize),
    a: usize,
    b: usize,
) {
    let rollback = b - a > 1 && v.slot.mode() == Mode::Running;
    if rollback {
        save(&mut gathering(v));
    }
    match gather(fx, &mut gathering(v), a, b) {
        Mode::Running => {}
        Mode::Suspended | Mode::Asleep => {
            let mut r = running(v);
            for f in a..b {
                fade_suspended(fx, &mut r, f);
            }
            return;
        }
        Mode::Muted => {
            let mut r = running(v);
            for f in a..b {
                fade_muted(fx, &mut r, f);
            }
            return;
        }
    }
    let d = v.slot.divisor;
    let first = first_tick(fx, d, a, b);
    let held = first.unwrap_or(b);
    if held > a
        && let Some(fault) = commit_hold(fx, &mut running(v), a, held)
    {
        mute(fx, &mut gathering(v), i, (a, b), rollback, fault);
        let mut r = running(v);
        for f in fault.0..b {
            fade_muted(fx, &mut r, f);
        }
        return;
    }
    let Some(t1) = first else {
        return;
    };
    let ticks = ticks_from(d, t1, b);
    let ports = (v.slot.signal_in.len(), v.slot.params.len());
    load_ticks(v.lane, (&v.signal_in, &v.param_rows), ports, (t1, d, ticks));
    let completed = match v.primitive.as_mut() {
        Some(Primitive::Direct(module)) => guarded(fx.hang, (lane, i), || {
            process(
                module.as_mut(),
                (&mut *v.slot, &mut *v.lane, &mut *v.sinks),
                ticks,
            );
        }),
        _ => true,
    };
    if !completed {
        let fault = panicked(fx, &mut running(v), t1);
        mute(fx, &mut gathering(v), i, (a, b), rollback, fault);
        let mut r = running(v);
        for f in t1..b {
            fade_muted(fx, &mut r, f);
        }
        return;
    }
    let mut r = running(v);
    expand(&mut r, (d, ticks), b - t1);
    if let Some(fault) = commit(fx, &mut r, t1, b) {
        mute(fx, &mut gathering(v), i, (a, b), rollback, fault);
        let mut r = running(v);
        for f in fault.0..b {
            fade_muted(fx, &mut r, f);
        }
    }
}

/// Whether block frame `f` is a tick of `slot`: its frame is a multiple of
/// the rate divisor (always, for divisor 1).
#[inline(always)]
pub(super) fn is_tick(fx: &Fixed<'_>, slot: &Slot, f: usize) -> bool {
    slot.divisor <= 1 || fx.frame(f).0.is_multiple_of(slot.divisor)
}

/// The first block frame in `a..b` whose frame is a multiple of `d`.
pub(super) fn first_tick(fx: &Fixed<'_>, d: u64, a: usize, b: usize) -> Option<usize> {
    let past = fx.frame(a).0 % d;
    let ahead = if past == 0 { 0 } else { d - past };
    let t = a.saturating_add(usize::try_from(ahead).unwrap_or(usize::MAX));
    (t < b).then_some(t)
}

/// The ticks of divisor `d` in `t1..b`, `t1` a tick.
pub(super) fn ticks_from(d: u64, t1: usize, b: usize) -> usize {
    let d = usize::try_from(d).unwrap_or(usize::MAX).max(1);
    (b - t1 - 1) / d + 1
}

/// Copies a source's external rows for block frames `a..a + len` into its
/// lane's call buffer, row-major (ADR 0038 §7). Nothing for another
/// instance. Allocates nothing.
#[inline(always)]
pub(super) fn load_external(fx: &Fixed<'_>, slot: &Slot, lane: &mut Lane, a: usize, len: usize) {
    for (r, row) in slot.external.clone().enumerate() {
        let from = row * fx.capacity + a;
        if let (Some(to), Some(from)) = (
            lane.call_external.get_mut(r * len..(r + 1) * len),
            fx.external.get(from..from + len),
        ) {
            to.copy_from_slice(from);
        }
    }
}

/// Copies the instance's summed signal inputs and effective parameter values
/// at its `ticks` ticks from block frame `t1` (one every `d` frames) into
/// its lane's call buffers, port-major: [`load_call`] for a divided rate.
pub(super) fn load_ticks<R: Own>(
    lane: &mut Lane,
    (signal_in, param_rows): (&R, &R),
    ports: (usize, usize),
    (t1, d, ticks): (usize, u64, usize),
) {
    let d = usize::try_from(d).unwrap_or(usize::MAX).max(1);
    let pairs = [
        (ports.0, signal_in, &mut lane.call_signals),
        (ports.1, param_rows, &mut lane.call_params),
    ];
    for (count, rows, call) in pairs {
        for p in 0..count {
            let Some(to) = call.get_mut(p * ticks..(p + 1) * ticks) else {
                continue;
            };
            for (j, to) in to.iter_mut().enumerate() {
                *to = rows.get(p, t1 + j * d).unwrap_or(0.0);
            }
        }
    }
}

/// After a divided-rate call of `ticks` ticks (one every `d` frames) from a
/// tick: spreads the lane's call outputs, port-major per tick, to one value
/// per frame of the `len` frames from that tick, each frame showing its
/// latest tick, in place (from the last row and frame back, so nothing is
/// overwritten before it is read); then keeps the last tick's values in
/// the slot's `hold`.
pub(super) fn expand<R>(r: &mut Run<'_, R>, (d, ticks): (u64, usize), len: usize) {
    let d = usize::try_from(d).unwrap_or(usize::MAX).max(1);
    let call = &mut r.lane.call_outputs;
    for p in (0..r.slot.hold.len()).rev() {
        for c in (0..len).rev() {
            let value = call.get(p * ticks + c / d).copied().unwrap_or(0.0);
            if let Some(to) = call.get_mut(p * len + c) {
                *to = value;
            }
        }
    }
    for (p, hold) in r.slot.hold.iter_mut().enumerate() {
        if let Some(&value) = call.get(p * len + len - 1) {
            *hold = value;
        }
    }
}

/// A divided-rate instance's frames `a..b` with no tick among them, running:
/// its outputs show its held values ([`commit`], with fade-ins as for any
/// value it writes). Returns a fault for [`mute`], as `commit` does (a held
/// value already passed the guard at its tick, so none is expected).
pub(super) fn commit_hold<R: Own>(
    fx: &Fixed<'_>,
    r: &mut Run<'_, R>,
    a: usize,
    b: usize,
) -> Option<(usize, PortId, FaultReason)> {
    let len = b - a;
    for (p, &value) in r.slot.hold.iter().enumerate() {
        if let Some(row) = r.lane.call_outputs.get_mut(p * len..(p + 1) * len) {
            row.fill(value);
        }
    }
    commit(fx, r, a, b)
}

/// Phase 2 for one state-output instance at frame `f` of the block.
pub(super) fn emit(fx: &Fixed<'_>, v: &mut CallView<'_>, (lane, i): (usize, usize), f: usize) {
    match v.slot.mode() {
        Mode::Running if !is_tick(fx, v.slot, f) => {
            if let Some(fault) = commit_hold(fx, &mut running(v), f, f + 1) {
                mute(fx, &mut gathering(v), i, (f, f + 1), false, fault);
                fade_muted(fx, &mut running(v), f);
            }
        }
        Mode::Running => {
            for sink in v.sinks.iter_mut() {
                sink.start_call(1);
            }
            let completed = match v.primitive.as_mut() {
                Some(Primitive::StateOutput(module)) => guarded(fx.hang, (lane, i), || {
                    if v.slot.latent {
                        await_due(fx, module.as_mut(), &*v.slot, &mut *v.out, (i, f));
                    }
                    emit_call(module.as_mut(), (&*v.slot, &mut *v.lane, &mut *v.sinks));
                }),
                _ => true,
            };
            if !completed {
                let fault = panicked(fx, &mut running(v), f);
                mute(fx, &mut gathering(v), i, (f, f + 1), false, fault);
                fade_muted(fx, &mut running(v), f);
                return;
            }
            let fault = commit(fx, &mut running(v), f, f + 1);
            keep_events(&mut running(v), f, f + 1, fault.map(|(n, _, _)| n));
            if let Some(fault) = fault {
                mute(fx, &mut gathering(v), i, (f, f + 1), false, fault);
                fade_muted(fx, &mut running(v), f);
            } else {
                hold_emitted(&mut running(v));
            }
        }
        Mode::Suspended | Mode::Asleep => fade_suspended(fx, &mut running(v), f),
        Mode::Muted => fade_muted(fx, &mut running(v), f),
    }
}

/// After a divided-rate instance's `emit` at a tick: its outputs hold what
/// it wrote until its next tick. Nothing for divisor 1 (no `hold`).
#[inline(always)]
pub(super) fn hold_emitted<R>(r: &mut Run<'_, R>) {
    for (hold, &value) in r.slot.hold.iter_mut().zip(&r.lane.call_outputs) {
        *hold = value;
    }
}

/// Phase 4 for one state-output instance at frame `f` of the block.
pub(super) fn absorb(fx: &Fixed<'_>, v: &mut CallView<'_>, (lane, i): (usize, usize), f: usize) {
    if gather(fx, &mut gathering(v), f, f + 1) != Mode::Running || !is_tick(fx, v.slot, f) {
        return;
    }
    let ports = (v.slot.signal_in.len(), v.slot.params.len());
    load_call(v.lane, (&v.signal_in, &v.param_rows), ports, f, 1);
    if let Some(Primitive::StateOutput(module)) = v.primitive.as_mut() {
        let completed = guarded(fx.hang, (lane, i), || {
            settle(fx, module.as_mut(), v.slot);
            absorb_call(module.as_mut(), (&mut *v.slot, &*v.lane));
        });
        count_frame(v.slot);
        if !completed {
            absorb_panicked(fx, &mut running(v), i, f);
        }
    }
}

/// Before the `emit` of a latent instance `i` at frame `f` (ADR 0019 §3):
/// offline, wait until its due result is in, so the render stays exact; in
/// real time never wait, and give up on a result that is not in. A result
/// given up on (or lost) is a `late_result` fault: the module outputs
/// silence for that block, and the fault is logged and counted. The
/// instance is not muted. Offline waiting yields the thread; real time
/// calls `due` once, and a due result it delivers is a `Delivered` record
/// (M2.7-4). An exact replay applies the outcome pushed for the frame
/// instead (`docs/semantics.md` §15).
pub(super) fn await_due(
    fx: &Fixed<'_>,
    module: &mut dyn StateOutputPrimitive,
    slot: &Slot,
    out: &mut Out,
    (i, f): (usize, usize),
) {
    if let Some((staged, queue)) = fx.script {
        let frame = fx.frame(f);
        // An outcome applies only at a due frame; one pushed for any other
        // frame stays unused, a mismatch.
        let pushed = staged
            .binary_search_by_key(&(i, frame), |s| (s.slot, s.frame))
            .ok()
            .filter(|_| due_frame(slot))
            .and_then(|k| staged.get(k))
            .and_then(|s| queue.get(s.entry));
        match pushed.map(|p| &p.outcome) {
            Some(Scripted::Missed(cause)) => {
                out.boundary.used = out.boundary.used.saturating_add(1);
                // Once, without waiting, as in real time: the module's own
                // bookkeeping (recycling) runs as it did live. The fault is
                // logged with the recorded cause.
                let _ = module.due();
                missed(fx, module, slot, out, (i, f), Some(*cause));
            }
            Some(Scripted::Delivered {
                words: Some(words),
                fnv1a64,
            }) => {
                out.boundary.used = out.boundary.used.saturating_add(1);
                if module.inject_result(words) {
                    check_hash(fx, module, out, (i, f), *fnv1a64);
                } else {
                    out.boundary.unreproduced = out.boundary.unreproduced.saturating_add(1);
                }
            }
            Some(Scripted::Delivered {
                words: None,
                fnv1a64,
            }) => {
                out.boundary.used = out.boundary.used.saturating_add(1);
                if wait_due(module) {
                    check_hash(fx, module, out, (i, f), *fnv1a64);
                } else {
                    out.boundary.unreproduced = out.boundary.unreproduced.saturating_add(1);
                    missed(fx, module, slot, out, (i, f), None);
                }
            }
            None => {
                if due_frame(slot) {
                    out.boundary.unscripted = out.boundary.unscripted.saturating_add(1);
                }
                if !wait_due(module) {
                    missed(fx, module, slot, out, (i, f), None);
                }
            }
        }
        return;
    }
    if fx.wait {
        if !wait_due(module) {
            missed(fx, module, slot, out, (i, f), None);
        }
        return;
    }
    if module.due() != Due::Ready {
        missed(fx, module, slot, out, (i, f), None);
    } else if due_frame(slot) {
        delivered(fx, module, slot, out, (i, f));
    }
}

/// Exact replay (M2.7-8): the result instance `i` shows at its due frame
/// (block frame `f`), recomputed or injected, against its recorded hash; a
/// difference is kept as the block's earliest mismatch. Allocates nothing.
pub(super) fn check_hash(
    fx: &Fixed<'_>,
    module: &dyn StateOutputPrimitive,
    out: &mut Out,
    (i, f): (usize, usize),
    recorded: Option<u64>,
) {
    if let Some(recorded) = recorded
        && fnv1a64_words(module.delivered_result()) != recorded
    {
        let at = Some((fx.frame(f), i));
        out.boundary.hash_mismatch = first_of(out.boundary.hash_mismatch, at);
    }
}

/// Offline: asks `due` until it is not `Pending`, yielding the thread;
/// whether the result is in.
pub(super) fn wait_due(module: &mut dyn StateOutputPrimitive) -> bool {
    loop {
        match module.due() {
            Due::Ready => return true,
            Due::Pending => std::thread::yield_now(),
            Due::Lost => return false,
        }
    }
}

/// Whether the latent instance's next frame is the first of a block whose
/// result is due: its `latent_frames` (frames run since it was prepared) at
/// a block boundary, from block *L* on (`module-contract.md`).
pub(super) fn due_frame(slot: &Slot) -> bool {
    slot.latency.is_some_and(|l| {
        let block = u64::from(l.block_frames.max(1));
        slot.latent_frames.is_multiple_of(block)
            && slot.latent_frames / block >= u64::from(l.latency_blocks)
    })
}

/// The module misses its due result: `miss`, counted and logged as a
/// `late_result` fault, with the cause an exact replay recorded
/// (`scripted`), else the one the module gives for its last `due` (asked
/// before `miss`, which may forget it).
pub(super) fn missed(
    fx: &Fixed<'_>,
    module: &mut dyn StateOutputPrimitive,
    slot: &Slot,
    out: &mut Out,
    (i, f): (usize, usize),
    scripted: Option<Option<LossCause>>,
) {
    let cause = scripted.unwrap_or_else(|| module.lost_cause());
    module.miss();
    out.late_results = out.late_results.saturating_add(1);
    let port = fx
        .output_ports
        .get(slot.signal_out.start)
        .or_else(|| fx.sink_ports.get(slot.event_out.start))
        .copied()
        .unwrap_or(PortId(usize::MAX));
    let record = LogRecord::Fault {
        frame: fx.frame(f),
        instance: InstanceId(i),
        port,
        reason: FaultReason::LateResult,
        cause,
    };
    push_record(&mut out.log, &mut out.log_overflows, record);
}

/// Real time: the due result was delivered. Counted, and recorded as a
/// `Delivered` record with the result's hash (M2.7-8, always), and with the
/// result's words when they are carried and fit the block's buffer
/// (allocates nothing).
pub(super) fn delivered(
    fx: &Fixed<'_>,
    module: &mut dyn StateOutputPrimitive,
    slot: &Slot,
    out: &mut Out,
    (i, f): (usize, usize),
) {
    out.boundary.delivered = out.boundary.delivered.saturating_add(1);
    let result = module.delivered_result();
    let fnv1a64 = fnv1a64_words(result);
    let (mut at, mut words, mut lost) = (0, 0, false);
    if fx.record_data && slot.result_words > 0 {
        let data = &mut out.boundary_data;
        if data.len() + result.len() <= data.capacity() {
            at = data.len() as u32;
            words = result.len() as u32;
            data.extend_from_slice(result);
        } else {
            lost = true;
            out.boundary.data_overflows = out.boundary.data_overflows.saturating_add(1);
        }
    }
    let record = LogRecord::Delivered {
        frame: fx.frame(f),
        instance: InstanceId(i),
        at,
        words,
        lost,
        fnv1a64,
    };
    push_record(&mut out.log, &mut out.log_overflows, record);
}

/// After an `absorb` of a latent instance: one more of its frames run.
pub(super) fn count_frame(slot: &mut Slot) {
    if slot.latency.is_some() {
        slot.latent_frames = slot.latent_frames.saturating_add(1);
    }
}

/// Exact replay, before an `absorb` of a latent instance: yields while the
/// module cannot yet accept the work `absorb` may submit
/// ([`StateOutputPrimitive::settle`]).
pub(super) fn settle(fx: &Fixed<'_>, module: &mut dyn StateOutputPrimitive, slot: &Slot) {
    if fx.script.is_none() || slot.latency.is_none() {
        return;
    }
    while module.settle() == Due::Pending {
        std::thread::yield_now();
    }
}

/// A view's parts for [`gather`].
#[inline(always)]
pub(super) fn gathering<'x, 't>(
    v: &'x mut CallView<'t>,
) -> Gather<'x, &'x mut Window<'t>, ViewSources<'x, 't>, ViewEvents<'x, 't>> {
    let (own, own_sinks) = (v.slot.signal_out.clone(), v.slot.event_out.clone());
    Gather {
        slot: &mut *v.slot,
        params: &mut *v.params,
        signal_in: &mut v.signal_in,
        param_rows: &mut v.param_rows,
        lane: &mut *v.lane,
        out: &mut *v.out,
        sources: ViewSources {
            reader: &v.sources,
            window: &v.outputs,
            own,
        },
        events: ViewEvents {
            reader: &v.events,
            sinks: &*v.emitted,
            own: own_sinks,
        },
    }
}

/// A view's parts for the rest of a call.
#[inline(always)]
pub(super) fn running<'x, 't>(v: &'x mut CallView<'t>) -> Run<'x, &'x mut Window<'t>> {
    Run {
        slot: &mut *v.slot,
        lane: &mut *v.lane,
        sinks: &mut *v.sinks,
        emitted: &mut *v.emitted,
        outputs: &mut v.outputs,
        held: &mut *v.held,
        out: &mut *v.out,
    }
}

/// One `process` call of a direct instance over `len` frames, from its
/// lane's call buffers: its gathered inputs (`load_call`) and events, into
/// its sinks (their call started).
#[inline(always)]
pub(super) fn process(
    module: &mut dyn DirectPrimitive,
    (slot, lane, sinks): (&mut Slot, &mut Lane, &mut [EventSink]),
    len: usize,
) {
    let (signal_in, out, params) = (
        slot.signal_in.len(),
        slot.signal_out.len(),
        slot.params.len(),
    );
    let inputs = Inputs::new(
        len,
        lane.call_signals.get(..signal_in * len).unwrap_or(&[]),
        lane.call_params.get(..params * len).unwrap_or(&[]),
        &slot.events,
        &slot.ends,
    )
    .with_table(slot.table.as_ref())
    .with_connected(&slot.connected)
    .with_sources_changed(if slot.fresh {
        &slot.sources_changed
    } else {
        &[]
    })
    .with_external(
        lane.call_external
            .get(..slot.external.len() * len)
            .unwrap_or(&[]),
    );
    let mut outputs = Outputs::new(
        len,
        lane.call_outputs.get_mut(..out * len).unwrap_or(&mut []),
        sinks,
    );
    module.process(&inputs, &mut outputs);
    seen(slot);
}

/// After an instance's call: the source changes it was handed are seen
/// (ADR 0037 §6). Allocates nothing.
#[inline(always)]
pub(super) fn seen(slot: &mut Slot) {
    if slot.fresh {
        slot.fresh = false;
        slot.sources_changed.fill(false);
    }
}

/// One `emit` call of a state-output instance (one frame), into its sinks
/// (their call started).
#[inline(always)]
pub(super) fn emit_call(
    module: &mut dyn StateOutputPrimitive,
    (slot, lane, sinks): (&Slot, &mut Lane, &mut [EventSink]),
) {
    let out = slot.signal_out.len();
    let mut outputs = Outputs::new(
        1,
        lane.call_outputs.get_mut(..out).unwrap_or(&mut []),
        sinks,
    );
    module.emit(&mut outputs);
}

/// One `absorb` call of a state-output instance (one frame), from its
/// lane's call buffers and events.
#[inline(always)]
pub(super) fn absorb_call(module: &mut dyn StateOutputPrimitive, (slot, lane): (&mut Slot, &Lane)) {
    let (signal_in, params) = (slot.signal_in.len(), slot.params.len());
    let inputs = Inputs::new(
        1,
        lane.call_signals.get(..signal_in).unwrap_or(&[]),
        lane.call_params.get(..params).unwrap_or(&[]),
        &slot.events,
        &slot.ends,
    )
    .with_table(slot.table.as_ref())
    .with_connected(&slot.connected)
    .with_sources_changed(if slot.fresh {
        &slot.sources_changed
    } else {
        &[]
    });
    module.absorb(&inputs);
    seen(slot);
}

/// Copies the instance's summed signal inputs and effective parameter values
/// for block frames `a..a + len` into its lane's call buffers, port-major;
/// `ports` is its (signal inputs, parameters).
#[inline(always)]
pub(super) fn load_call<R: Own>(
    lane: &mut Lane,
    (signal_in, param_rows): (&R, &R),
    ports: (usize, usize),
    a: usize,
    len: usize,
) {
    let pairs = [
        (ports.0, signal_in, &mut lane.call_signals),
        (ports.1, param_rows, &mut lane.call_params),
    ];
    for (count, rows, call) in pairs {
        for p in 0..count {
            let from = rows.frames(p, (a, a + len));
            match (call.get_mut(p * len..(p + 1) * len), from) {
                // One frame (k = 1, state units, cycles): a store, not a call
                // to `memcpy` per port.
                (Some([to]), Some([from])) => *to = *from,
                (Some(to), Some(from)) => to.copy_from_slice(from),
                _ => {}
            }
        }
    }
}
