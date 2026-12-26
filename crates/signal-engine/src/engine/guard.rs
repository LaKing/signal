//! What a call works on, its parameter bases applied, and the fault guard:
//! a contained panic, a value out of range, the mute and its fades, the log.

use super::*;

/// What [`gather`] works on for one instance: its slot, parameters, rows of
/// the signal input and parameter value buffers, lane and log, and where it
/// reads its sources' outputs and events.
pub(super) struct Gather<'x, R, S, E> {
    pub(super) slot: &'x mut Slot,
    pub(super) params: &'x mut [Param],
    pub(super) signal_in: R,
    pub(super) param_rows: R,
    pub(super) lane: &'x mut Lane,
    pub(super) out: &'x mut Out,
    pub(super) sources: S,
    pub(super) events: E,
}

/// What the rest of a call (its fault guard and commit, events, fades and
/// holds) works on for one instance: its slot, lane, sinks and the events
/// they keep, its rows of the output buffer, held outputs and the log.
pub(super) struct Run<'x, R> {
    pub(super) slot: &'x mut Slot,
    pub(super) lane: &'x mut Lane,
    pub(super) sinks: &'x mut [EventSink],
    pub(super) emitted: &'x mut [Vec<Event>],
    pub(super) outputs: R,
    pub(super) held: &'x mut [f64],
    pub(super) out: &'x mut Out,
}

/// The staged external events for `target` at block frame `f`, by sequence.
pub(super) fn staged_at(staged: &[Staged], target: PortId, f: usize) -> &[Staged] {
    let key = (target.0, f);
    let start = staged.partition_point(|e| (e.target, e.frame) < key);
    let end = staged.partition_point(|e| (e.target, e.frame) <= key);
    staged.get(start..end).unwrap_or(&[])
}

/// One event arriving at an event input: (target, the call's first frame,
/// its frame, payload, source).
pub(super) type Arrival = (PortId, usize, usize, EventPayload, LogSource);

/// One event arriving at event input `target` at block frame `f`: delivered
/// and logged, or discarded while the instance is suspended or muted.
pub(super) fn deliver(
    fx: &Fixed<'_>,
    buffer: &mut Vec<Event>,
    out: &mut Out,
    discards: &mut u64,
    mode: Mode,
    (target, a, f, payload, source): Arrival,
) {
    let frame = fx.frame(f);
    let record = match mode {
        Mode::Running => {
            if buffer.len() >= buffer.capacity() {
                // Unreachable within the construction-time bound; never
                // reallocate, never call it delivered.
                out.input_overflows = out.input_overflows.saturating_add(1);
                return;
            }
            let offset = u32::try_from(f - a).unwrap_or(u32::MAX);
            buffer.push(Event { offset, payload });
            LogRecord::Event {
                frame,
                target,
                payload,
                source,
            }
        }
        // Asleep: unreachable, as an event to an event input wakes the
        // group first (ADR 0044 §11).
        Mode::Suspended | Mode::Muted | Mode::Asleep => {
            *discards = discards.saturating_add(1);
            let reason = if mode == Mode::Muted {
                DiscardReason::Muted
            } else {
                DiscardReason::Suspended
            };
            LogRecord::Discard {
                frame,
                target,
                payload,
                source,
                reason,
            }
        }
    };
    push_record(&mut out.log, &mut out.log_overflows, record);
}

/// One event arriving at a parameter: (target, its frame, payload, source).
pub(super) type ParamArrival = (PortId, usize, EventPayload, LogSource);

/// One event arriving at parameter `target` at block frame `f`: applied to
/// its base (or held while suspended) and logged, or discarded.
pub(super) fn apply(
    fx: &Fixed<'_>,
    (base, held_modulation): (&mut Base, &mut Option<f64>),
    out: &mut Out,
    discards: &mut u64,
    mode: Mode,
    (target, f, payload, source): ParamArrival,
) {
    let applied = match mode {
        Mode::Running | Mode::Asleep => Some(base.apply(payload)),
        Mode::Suspended => Some(base.apply_suspended(payload)),
        Mode::Muted => None,
    };
    // A set releases modulation held from removed sources (§12).
    if applied == Some(Applied::Yes) && is_set(payload) {
        *held_modulation = None;
    }
    let reason = match (applied, mode) {
        (Some(Applied::Yes), _) => None,
        (None, _) => Some(DiscardReason::Muted),
        (Some(Applied::NotAParameterEvent), Mode::Suspended) => Some(DiscardReason::Suspended),
        (Some(Applied::NotAParameterEvent), _) => Some(DiscardReason::NotAParameterEvent),
    };
    let frame = fx.frame(f);
    let record = match reason {
        None => LogRecord::Event {
            frame,
            target,
            payload,
            source,
        },
        Some(reason) => {
            *discards = discards.saturating_add(1);
            LogRecord::Discard {
                frame,
                target,
                payload,
                source,
                reason,
            }
        }
    };
    push_record(&mut out.log, &mut out.log_overflows, record);
}

/// Runs one call of instance `i` of a primitive on lane `lane`; false if it
/// panicked. The panic goes no further, nor does one from its payload's
/// destructor ([`caught`]): the caller mutes the instance
/// (`docs/semantics.md` §14). Nothing of the call is trusted, so nothing it
/// wrote is read again. In real time the lane's slot of the hang probe names
/// the instance while the call runs (M2.7-9): a call that never returns is
/// not contained, only reported.
#[inline(always)]
pub(super) fn guarded(
    hang: Option<&HangProbe>,
    (lane, i): (usize, usize),
    call: impl FnOnce(),
) -> bool {
    if let Some(hang) = hang {
        hang.enter(lane, i);
    }
    let completed = caught(call);
    if let Some(hang) = hang {
        hang.leave(lane);
    }
    completed
}

/// After a `process` or `emit` call over frames `a..` panicked: none of its
/// outputs or events is published, and the outputs fade from what readers
/// saw at `a − 1`, as for a fault found at `a` ([`commit`]). Returns the
/// fault for [`mute`]: frame `a`, the first output port (signal, then event;
/// none for an instance without outputs), reason `panic`.
pub(super) fn panicked<R: Own>(
    fx: &Fixed<'_>,
    r: &mut Run<'_, R>,
    a: usize,
) -> (usize, PortId, FaultReason) {
    for (p, o) in r.slot.signal_out.clone().enumerate() {
        let visible = previous(fx.outputs, &r.outputs, (o, p), a);
        if let Some(held) = r.held.get_mut(p) {
            *held = visible;
        }
    }
    (a, first_port(fx, r.slot), FaultReason::Panic)
}

/// After an `absorb` at frame `f` panicked: frame `f`'s outputs were already
/// published by its `emit` and stand; the instance is muted from `f + 1`,
/// its outputs fading from those of `f`, and the fault is logged at `f`.
pub(super) fn absorb_panicked<R: Own>(fx: &Fixed<'_>, r: &mut Run<'_, R>, i: usize, f: usize) {
    for p in 0..r.slot.signal_out.len() {
        let visible = r.outputs.get(p, f).unwrap_or(0.0);
        if let Some(held) = r.held.get_mut(p) {
            *held = visible;
        }
    }
    r.slot.fault = Some(0);
    let record = LogRecord::Fault {
        frame: fx.frame(f),
        instance: InstanceId(i),
        port: first_port(fx, r.slot),
        reason: FaultReason::Panic,
        cause: None,
    };
    push_record(&mut r.out.log, &mut r.out.log_overflows, record);
}

/// An instance's first output port, signal before event, for a fault that no
/// output caused; `PortId(usize::MAX)` (no port in the log line) if it has
/// none.
pub(super) fn first_port(fx: &Fixed<'_>, slot: &Slot) -> PortId {
    fx.output_ports
        .get(slot.signal_out.start)
        .filter(|_| !slot.signal_out.is_empty())
        .or_else(|| {
            fx.sink_ports
                .get(slot.event_out.start)
                .filter(|_| !slot.event_out.is_empty())
        })
        .copied()
        .unwrap_or(PortId(usize::MAX))
}

/// Saves what a block call's gather changes, for [`restore`].
pub(super) fn save<R, S, E>(g: &mut Gather<'_, R, S, E>) {
    let lane = &mut *g.lane;
    lane.saved_params.clear();
    for param in g.params.iter() {
        if lane.saved_params.len() < lane.saved_params.capacity() {
            lane.saved_params.push((param.base, param.held_modulation));
        }
    }
    lane.saved = Saved {
        log_len: g.out.log.len(),
        log_overflows: g.out.log_overflows,
        input_overflows: g.out.input_overflows,
        discards: g.slot.discards,
        suspension_discards: g.slot.suspension_discards,
    };
}

/// Undoes the gather since [`save`].
pub(super) fn restore<R, S, E>(g: &mut Gather<'_, R, S, E>) {
    let lane = &*g.lane;
    for (param, &(base, held)) in g.params.iter_mut().zip(&lane.saved_params) {
        param.base = base;
        param.held_modulation = held;
    }
    g.slot.discards = lane.saved.discards;
    g.slot.suspension_discards = lane.saved.suspension_discards;
    g.out.log.truncate(lane.saved.log_len);
    g.out.log_overflows = lane.saved.log_overflows;
    g.out.input_overflows = lane.saved.input_overflows;
}

/// After a call of a running instance over frames `a..b` of the block: the
/// fault guard, frame by frame, then that frame's outputs become visible,
/// with the resume (or swap) fade-in on `audio` outputs. A fault found at
/// frame n acts exactly from n: the outputs fade from what readers saw at
/// n − 1. Returns the fault for [`finish`].
pub(super) fn commit<R: Own>(
    fx: &Fixed<'_>,
    r: &mut Run<'_, R>,
    a: usize,
    b: usize,
) -> Option<(usize, PortId, FaultReason)> {
    let len = b - a;
    let (out, events) = (r.slot.signal_out.clone(), r.slot.event_out.clone());
    let mut fault = None;
    let event_faults = event_fault(r.sinks, fx.sink_ports.get(events).unwrap_or(&[]), len);
    for c in 0..len {
        let found = check(
            r.lane.call_outputs.get(..out.len() * len).unwrap_or(&[]),
            len,
            c,
            fx.output_ports.get(out.clone()).unwrap_or(&[]),
            event_faults,
        );
        if let Some((port, reason)) = found {
            fault = Some((a + c, port, reason));
            break;
        }
        let f = a + c;
        let fade = r.slot.fade;
        for (p, o) in out.clone().enumerate() {
            let audio = fx.output_audio.get(o).copied().unwrap_or(false);
            let live = r.lane.call_outputs.get(p * len + c).copied().unwrap_or(0.0);
            let visible = match fade {
                Fade::In(j) if audio => fade_in(live, j, fx.fade_len),
                _ => live,
            };
            r.outputs.set(p, f, visible);
        }
        if let Fade::In(j) = fade {
            let next = j.saturating_add(1);
            r.slot.fade = if next >= fx.fade_len {
                Fade::None
            } else {
                Fade::In(next)
            };
        }
    }

    if let Some((n, _, _)) = fault {
        // Fade from what readers saw at frame n − 1.
        for (p, o) in out.enumerate() {
            let visible = previous(fx.outputs, &r.outputs, (o, p), n);
            if let Some(held) = r.held.get_mut(p) {
                *held = visible;
            }
        }
    }
    fault
}

/// The fault guard mutes the instance after a call that faulted at frame `n`
/// (`fault`; with `rollback`, the gather of the frames after it is undone
/// and done again as for a muted instance, by `regather`), and logs the
/// fault; the caller then fades its outputs from `n`.
pub(super) fn mute<R, S, E>(
    fx: &Fixed<'_>,
    g: &mut Gather<'_, R, S, E>,
    i: usize,
    (a, b): (usize, usize),
    rollback: bool,
    (n, port, reason): (usize, PortId, FaultReason),
) where
    R: Own,
    S: Sources,
    E: Emitted,
{
    if rollback && n + 1 < b {
        restore(g);
        gather(fx, g, a, n + 1);
        g.slot.fault = Some(0);
        gather(fx, g, n + 1, b);
    } else {
        g.slot.fault = Some(0);
    }
    let record = LogRecord::Fault {
        frame: fx.frame(n),
        instance: InstanceId(i),
        port,
        reason,
        cause: None,
    };
    push_record(&mut g.out.log, &mut g.out.log_overflows, record);
}

/// The call's events over frames `a..b` for their receivers, up to the
/// fault's frame `fault` if there is one.
pub(super) fn keep_events<R>(r: &mut Run<'_, R>, a: usize, b: usize, fault: Option<usize>) {
    let len = b - a;
    let until = fault.map_or(len, |n| n - a);
    for (sink, store) in r.sinks.iter().zip(r.emitted.iter_mut()) {
        for event in sink.events() {
            let c = (event.offset as usize).min(len - 1);
            if c >= until {
                continue;
            }
            if store.len() < store.capacity() {
                let offset = u32::try_from(a + c).unwrap_or(u32::MAX);
                let kept = Event {
                    offset,
                    payload: event.payload,
                };
                // Kept in frame order, each frame's in emission order (a
                // stable insertion: after every event of its frame), so a
                // receiver finds a frame's events by binary search
                // ([`at_frame`]). Emitted in frame order, as modules do, it
                // is a push; out of order, a shift within the capacity.
                if store.last().is_none_or(|last| last.offset <= offset) {
                    store.push(kept);
                } else {
                    let at = store.partition_point(|e| e.offset <= offset);
                    store.insert(at, kept);
                }
            } else {
                // Unreachable: a sink keeps 16 events per frame.
                r.out.input_overflows = r.out.input_overflows.saturating_add(1);
            }
        }
    }
}

/// A suspended instance's frame `f`: `audio` outputs take the next fade-out
/// frame (exactly 0 from the F-th suspended frame on), the other outputs hold
/// what readers saw in the frame before.
pub(super) fn fade_suspended<R: Own>(fx: &Fixed<'_>, r: &mut Run<'_, R>, f: usize) {
    let fade = r.slot.fade;
    for (p, o) in r.slot.signal_out.clone().enumerate() {
        let audio = fx.output_audio.get(o) == Some(&true);
        let value = match fade {
            Fade::Out(j) if audio => {
                fade_out(r.held.get(p).copied().unwrap_or(0.0), j, fx.fade_len)
            }
            _ => previous(fx.outputs, &r.outputs, (o, p), f),
        };
        r.outputs.set(p, f, value);
    }
    if let Fade::Out(j) = fade {
        r.slot.fade = Fade::Out(j.saturating_add(1));
    }
}

/// A muted instance's frame `f`: every signal output takes the next frame of
/// the 64-frame fault fade (exactly 0 from its 64th frame on).
pub(super) fn fade_muted<R: Own>(fx: &Fixed<'_>, r: &mut Run<'_, R>, f: usize) {
    for (p, o) in r.slot.signal_out.clone().enumerate() {
        let value = match r.slot.fault {
            Some(j) => fade_out(r.held.get(p).copied().unwrap_or(0.0), j, FAULT_FADE_FRAMES),
            None => previous(fx.outputs, &r.outputs, (o, p), f),
        };
        r.outputs.set(p, f, value);
    }
    if let Some(j) = r.slot.fault {
        r.slot.fault = Some(j.saturating_add(1));
    }
}

/// Port `global` (the instance's port `local`) in the frame before block
/// frame `f`: from its rows (a view's window holds the frame before its
/// call), or from `last` (the previous block's last frame) at the block's
/// first frame.
pub(super) fn previous(
    last: &[f64],
    rows: &impl Own,
    (global, local): (usize, usize),
    f: usize,
) -> f64 {
    let value = match f.checked_sub(1) {
        Some(before) => rows.get(local, before),
        None => last.get(global).copied(),
    };
    value.unwrap_or(0.0)
}

/// The address of port `name` of `instance`.
pub(super) fn port_address(
    instance: &InstanceAddress,
    name: &'static str,
) -> Result<PortAddress, EngineError> {
    PortAddress::new(instance, name).map_err(|_| EngineError::InvalidPortName {
        instance: instance.clone(),
        name,
    })
}

/// Whether a `set` or `ramp` carries a finite value (a trigger always does).
pub(super) fn finite(payload: EventPayload) -> bool {
    match payload {
        EventPayload::Set(value) | EventPayload::Ramp { to: value, .. } => value.is_finite(),
        EventPayload::Trigger => true,
    }
}

/// Whether `payload` sets a base at once: `set`, or `ramp` over 0 frames.
pub(super) fn is_set(payload: EventPayload) -> bool {
    matches!(
        payload,
        EventPayload::Set(_) | EventPayload::Ramp { frames: 0, .. }
    )
}

/// One external event of the current block, delivered at block frame
/// `frame`, resolved against `plan`; `None`, and counted, when it has no
/// target there or a non-finite value.
pub(super) fn resolve(
    plan: &PlanState,
    discards: &mut InputDiscards,
    event: &ExternalEvent,
    frame: usize,
    pushed: bool,
    ordinal: u64,
) -> Option<Staged> {
    let target = match plan.role_of(&event.target) {
        Some((target, Role::EventIn(_) | Role::Param(_))) => target,
        _ => {
            discards.unrouted = discards.unrouted.saturating_add(1);
            return None;
        }
    };
    if !finite(event.payload) {
        discards.invalid = discards.invalid.saturating_add(1);
        return None;
    }
    Some(Staged {
        target,
        frame,
        sequence: event.sequence,
        pushed,
        ordinal,
        payload: event.payload,
    })
}

/// Stages `item`; never allocates.
pub(super) fn push_staged(staged: &mut Vec<Staged>, overflows: &mut u64, item: Option<Staged>) {
    let Some(item) = item else {
        return;
    };
    if staged.len() >= staged.capacity() {
        // Unreachable within the construction-time bound; never reallocate.
        *overflows = overflows.saturating_add(1);
        return;
    }
    staged.push(item);
}

/// The canonical-order sum of `scale · output`, starting from +0.
pub(super) fn sum(sources: &[(usize, f64)], outputs: &[f64]) -> f64 {
    sources.iter().fold(0.0, |total, &(o, scale)| {
        total + scale * outputs.get(o).copied().unwrap_or(0.0)
    })
}

/// The fault guard for frame `c` of a call of `len` frames: the first output,
/// signal outputs then event outputs in descriptor order, that is non-finite,
/// larger than 10⁶ in magnitude, or an event output that dropped an event at
/// that frame (more than 16 in it). `events` is the call's first event
/// fault ([`event_fault`]), found once per call.
pub(super) fn check(
    signals: &[f64],
    len: usize,
    c: usize,
    signal_ports: &[PortId],
    events: Option<(usize, PortId, FaultReason)>,
) -> Option<(PortId, FaultReason)> {
    for (p, &port) in signal_ports.iter().enumerate() {
        if let Some(reason) = signals.get(p * len + c).copied().and_then(fault_of) {
            return Some((port, reason));
        }
    }
    events
        .filter(|(at, _, _)| *at == c)
        .map(|(_, port, reason)| (port, reason))
}

/// The first event fault of a call of `len` frames, as [`check`] meets it
/// frame by frame: the earliest frame, and at it the first event output in
/// descriptor order, that dropped an event there (its overflow first) or
/// holds an event whose value is a fault, the first such in emission
/// order. One pass over each output's events (review 2026-11-01: a scan of
/// every event at every frame was quadratic in the frames per call).
pub(super) fn event_fault(
    sinks: &[EventSink],
    sink_ports: &[PortId],
    len: usize,
) -> Option<(usize, PortId, FaultReason)> {
    let mut first: Option<(usize, PortId, FaultReason)> = None;
    for (sink, &port) in sinks.iter().zip(sink_ports) {
        // This output's earliest: its overflow, or its first bad event at an
        // earlier frame.
        let mut own = sink
            .first_overflow()
            .map(|c| (c, port, FaultReason::EventOverflow));
        for event in sink.events() {
            let c = (event.offset as usize).min(len.saturating_sub(1));
            if own.is_some_and(|(at, _, _)| at <= c) {
                continue;
            }
            let value = match event.payload {
                EventPayload::Set(value) | EventPayload::Ramp { to: value, .. } => value,
                EventPayload::Trigger => continue,
            };
            if let Some(reason) = fault_of(value) {
                own = Some((c, port, reason));
            }
        }
        // An earlier output wins a tie (descriptor order).
        if let Some(own) = own
            && first.is_none_or(|(at, _, _)| own.0 < at)
        {
            first = Some(own);
        }
    }
    first
}

/// The most of `frames` (sorted) within any `window` consecutive frames.
pub(super) fn most_within(frames: &[u64], window: u64) -> usize {
    let mut most = 0;
    let mut first = 0;
    for (last, &frame) in frames.iter().enumerate() {
        while frames
            .get(first)
            .is_some_and(|&f| f.saturating_add(window) <= frame)
        {
            first += 1;
        }
        most = most.max(last + 1 - first);
    }
    most
}

pub(super) fn fault_of(value: f64) -> Option<FaultReason> {
    if !value.is_finite() {
        Some(FaultReason::NonFinite)
    } else if value.abs() > FAULT_MAGNITUDE {
        Some(FaultReason::Magnitude)
    } else {
        None
    }
}

/// Appends `record` if the log has room; never allocates.
pub(super) fn push_record(log: &mut Vec<LogRecord>, overflows: &mut u64, record: LogRecord) {
    if log.len() < log.capacity() {
        log.push(record);
    } else {
        *overflows = overflows.saturating_add(1);
    }
}

#[cfg(test)]
mod event_fault_tests {
    //! [`event_fault`]'s order (review 2026-11-01, P3): the earliest frame
    //! wins; at one frame the earlier output in descriptor order, and within
    //! one output its overflow, then its first bad event in emission order.

    use super::{EventSink, FaultReason, PortId, event_fault};
    use signal_core::{Event, EventPayload};

    fn set(offset: u32, value: f64) -> Event {
        Event {
            offset,
            payload: EventPayload::Set(value),
        }
    }

    /// A per-frame sink of `per_frame` events in a call of `len` frames,
    /// holding `events` (those beyond `per_frame` at a frame overflow).
    fn sink(per_frame: usize, len: usize, events: &[Event]) -> EventSink {
        let mut sink = EventSink::per_frame(per_frame, len);
        sink.start_call(len);
        for event in events {
            sink.push(*event);
        }
        sink
    }

    #[test]
    fn the_earliest_frame_wins_over_descriptor_order() {
        let sinks = [sink(4, 8, &[set(5, f64::NAN)]), sink(4, 8, &[set(2, 2e6)])];
        let found = event_fault(&sinks, &[PortId(0), PortId(1)], 8);
        assert_eq!(found, Some((2, PortId(1), FaultReason::Magnitude)));
    }

    #[test]
    fn at_one_frame_the_earlier_output_wins() {
        let sinks = [sink(4, 8, &[set(3, 2e6)]), sink(4, 8, &[set(3, f64::NAN)])];
        let found = event_fault(&sinks, &[PortId(7), PortId(9)], 8);
        assert_eq!(found, Some((3, PortId(7), FaultReason::Magnitude)));
    }

    #[test]
    fn within_an_output_the_first_bad_event_emitted_wins_a_frame() {
        // Two bad events at frame 4: the one emitted first; a later-emitted
        // one at an earlier frame is earlier still.
        let sinks = [sink(4, 8, &[set(4, f64::INFINITY), set(4, 3e6)])];
        let found = event_fault(&sinks, &[PortId(0)], 8);
        assert_eq!(found, Some((4, PortId(0), FaultReason::NonFinite)));
        let sinks = [sink(4, 8, &[set(4, 3e6), set(1, f64::NAN)])];
        let found = event_fault(&sinks, &[PortId(0)], 8);
        assert_eq!(found, Some((1, PortId(0), FaultReason::NonFinite)));
    }

    #[test]
    fn an_overflow_comes_before_a_bad_event_at_its_frame() {
        // One event a frame: the second at frame 2 overflows, and the first
        // there is a fault too.
        let sinks = [sink(1, 8, &[set(2, f64::NAN), set(2, 0.5)])];
        let found = event_fault(&sinks, &[PortId(0)], 8);
        assert_eq!(found, Some((2, PortId(0), FaultReason::EventOverflow)));
        // A bad event before the overflow's frame wins.
        let sinks = [sink(1, 8, &[set(1, f64::NAN), set(2, 0.5), set(2, 0.5)])];
        let found = event_fault(&sinks, &[PortId(0)], 8);
        assert_eq!(found, Some((1, PortId(0), FaultReason::NonFinite)));
    }

    #[test]
    fn an_offset_past_the_call_counts_at_its_last_frame_and_triggers_never() {
        let sinks = [sink(
            4,
            4,
            &[
                Event {
                    offset: 0,
                    payload: EventPayload::Trigger,
                },
                set(9, f64::NAN),
            ],
        )];
        let found = event_fault(&sinks, &[PortId(0)], 4);
        assert_eq!(found, Some((3, PortId(0), FaultReason::NonFinite)));
        assert_eq!(
            event_fault(&[sink(4, 4, &[set(0, 1.0)])], &[PortId(0)], 4),
            None
        );
    }
}
