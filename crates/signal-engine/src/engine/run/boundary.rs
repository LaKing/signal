//! A latent module's blocks: given out, awaited, and delivered at their
//! frame (ADR 0020).

use super::{Fixed, absorb_call, commit_hold, emit_call, is_tick, load_call, running};
use crate::engine::*;

/// Phase 2 for one state-output instance at frame `f` of the block.
pub(in crate::engine) fn emit(
    fx: &Fixed<'_>,
    v: &mut CallView<'_>,
    (lane, i): (usize, usize),
    f: usize,
) {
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
pub(in crate::engine) fn hold_emitted<R>(r: &mut Run<'_, R>) {
    for (hold, &value) in r.slot.hold.iter_mut().zip(&r.lane.call_outputs) {
        *hold = value;
    }
}

/// Phase 4 for one state-output instance at frame `f` of the block.
pub(in crate::engine) fn absorb(
    fx: &Fixed<'_>,
    v: &mut CallView<'_>,
    (lane, i): (usize, usize),
    f: usize,
) {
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
pub(in crate::engine) fn await_due(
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
pub(in crate::engine) fn check_hash(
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
pub(in crate::engine) fn wait_due(module: &mut dyn StateOutputPrimitive) -> bool {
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
pub(in crate::engine) fn due_frame(slot: &Slot) -> bool {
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
pub(in crate::engine) fn missed(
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
pub(in crate::engine) fn delivered(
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
pub(in crate::engine) fn count_frame(slot: &mut Slot) {
    if slot.latency.is_some() {
        slot.latent_frames = slot.latent_frames.saturating_add(1);
    }
}

/// Exact replay, before an `absorb` of a latent instance: yields while the
/// module cannot yet accept the work `absorb` may submit
/// ([`StateOutputPrimitive::settle`]).
pub(in crate::engine) fn settle(
    fx: &Fixed<'_>,
    module: &mut dyn StateOutputPrimitive,
    slot: &Slot,
) {
    if fx.script.is_none() || slot.latency.is_none() {
        return;
    }
    while module.settle() == Due::Pending {
        std::thread::yield_now();
    }
}

/// A view's parts for [`gather`].
#[inline(always)]
pub(in crate::engine) fn gathering<'x, 't>(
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
