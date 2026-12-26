use signal_core::DirectPrimitive;
use signal_core::{Event, EventPayload, Inputs, Outputs, Table};

use super::{Audition, NoteSeq, audition_value, read_audition};

use crate::pattern::compile_notes;
use crate::testing::context;
use signal_core::EventSink;

fn notes(length: f64, notes: &[[f64; 4]]) -> Table {
    let source = Table::new(4, notes.concat()).unwrap();
    compile_notes(&[length], &source).unwrap()
}

/// Runs `frames` frames with a tick on every frame in `ticks` (one per
/// frame, or the count in a `Set`), returning per frame (gate, key,
/// position) and the on/off frames.
fn run(
    table: Option<&Table>,
    ppq: f64,
    ticks: &[(u32, EventPayload)],
    frames: usize,
) -> (Vec<[f64; 3]>, Vec<u64>, Vec<u64>) {
    let mut seq = NoteSeq::default();
    seq.prepare(&context(48_000.0, frames, 1));
    let events: Vec<Event> = ticks
        .iter()
        .map(|&(offset, payload)| Event { offset, payload })
        .collect();
    let ends = [events.len(), events.len()];
    let parameters = vec![ppq; frames];
    let mut signals = vec![0.0; 5 * frames];
    let mut sinks = vec![EventSink::per_frame(16, frames); 2];
    for sink in &mut sinks {
        sink.start_call(frames);
    }
    seq.process(
        &Inputs::new(frames, &[], &parameters, &events, &ends).with_table(table),
        &mut Outputs::new(frames, &mut signals, &mut sinks),
    );
    let state = (0..frames)
        .map(|n| [signals[n], signals[frames + n], signals[4 * frames + n]])
        .collect();
    let at = |sink: &EventSink| sink.events().iter().map(|e| u64::from(e.offset)).collect();
    (state, at(&sinks[0]), at(&sinks[1]))
}

/// A `notes` event: (key, velocity in 127ths, 0 an off), `None` a Trigger.
type NoteEvent = Option<(u32, u32)>;

/// Runs `frames` frames as [`run`] does, `audition` events on their
/// port: every frame's `notes` events, as (key, velocity in 127ths, 0
/// an off; `None` for a Trigger), and the final `dropped`.
fn poly_run(
    table: Option<&Table>,
    ppq: f64,
    ticks: &[(u32, EventPayload)],
    audition: &[(u32, EventPayload)],
    frames: usize,
) -> (Vec<Vec<NoteEvent>>, f64) {
    let mut seq = NoteSeq::default();
    seq.prepare(&context(48_000.0, frames, 1));
    let mut events: Vec<Event> = ticks
        .iter()
        .map(|&(offset, payload)| Event { offset, payload })
        .collect();
    let ends_ticks = events.len();
    events.extend(
        audition
            .iter()
            .map(|&(offset, payload)| Event { offset, payload }),
    );
    let ends = [ends_ticks, ends_ticks, events.len()];
    let parameters = vec![ppq; frames];
    let mut signals = vec![0.0; 6 * frames];
    let mut sinks = vec![EventSink::per_frame(16, frames); 3];
    for sink in &mut sinks {
        sink.start_call(frames);
    }
    seq.process(
        &Inputs::new(frames, &[], &parameters, &events, &ends).with_table(table),
        &mut Outputs::new(frames, &mut signals, &mut sinks),
    );
    let mut per = vec![Vec::new(); frames];
    for e in sinks[2].events() {
        per[e.offset as usize].push(match e.payload {
            EventPayload::Set(x) => Some(((x / 128.0) as u32, (x % 128.0) as u32)),
            _ => None,
        });
    }
    (per, signals[6 * frames - 1])
}

/// ADR 0044 §3: a chord's every note on `notes`, its offs at their ends;
/// a key ending and starting again on one frame is an off then an on.
#[test]
fn notes_carries_every_note_of_a_chord() {
    let table = notes(
        4.0,
        &[
            [60.0, 0.0, 2.0, 1.0],
            [64.0, 0.0, 1.0, 1.0],
            [67.0, 0.0, 1.0, 0.8],
            [64.0, 1.0, 1.0, 1.0],
        ],
    );
    // 1 tick per beat, a tick each frame.
    let (per, dropped) = poly_run(Some(&table), 1.0, &every_frame(4), &[], 4);
    assert_eq!(per[0], [Some((60, 127)), Some((64, 127)), Some((67, 102))]);
    // Frame 1: 64 ends and starts again (off, on), 67 ends.
    assert_eq!(per[1], [Some((64, 0)), Some((67, 0)), Some((64, 127))]);
    assert_eq!(per[2], [Some((60, 0)), Some((64, 0))]);
    assert_eq!(dropped, 0.0);
}

/// An audition key adds to the pattern's; a key from both gets one on,
/// and its off once both ended. A reset ends the pattern's keys only.
#[test]
fn notes_merges_audition_and_a_reset_keeps_it() {
    let table = notes(4.0, &[[60.0, 0.0, 3.0, 1.0]]);
    let audition = [
        (0, EventPayload::Set(audition_value(64, 1.0, true))),
        (1, EventPayload::Set(audition_value(60, 0.5, true))),
        (2, EventPayload::Set(audition_value(60, 0.0, false))),
    ];
    let (per, _) = poly_run(Some(&table), 1.0, &every_frame(5), &audition, 5);
    assert_eq!(per[0], [Some((60, 127)), Some((64, 127))]);
    // 60 already sounds from the pattern: no second on.
    assert!(per[1].is_empty(), "{:?}", per[1]);
    // Audition 60 released; the pattern still holds 60: no off yet.
    assert!(per[2].is_empty(), "{:?}", per[2]);
    // The pattern note ends after 3 ticks: off on frame 3.
    assert_eq!(per[3], [Some((60, 0))]);
}

/// More than 16 changes on a frame: a Trigger, then the keys sounding
/// at its end (at most 15), the rest counted in `dropped`.
#[test]
fn notes_reduces_a_crowded_frame() {
    let chord: Vec<[f64; 4]> = (0..20)
        .map(|k| [40.0 + f64::from(k), 0.0, 1.0, 1.0])
        .collect();
    let table = notes(4.0, &chord);
    let (per, dropped) = poly_run(Some(&table), 1.0, &every_frame(2), &[], 2);
    assert_eq!(per[0][0], None, "a Trigger first");
    assert_eq!(per[0].len(), 16);
    // Latest start first, then highest key: every start shares an order
    // count rising by key, so the highest keys are kept.
    assert_eq!(per[0][1], Some((59, 127)));
    assert_eq!(dropped, 5.0);
}

fn every_frame(frames: u32) -> Vec<(u32, EventPayload)> {
    (0..frames).map(|n| (n, EventPayload::Trigger)).collect()
}

/// At 2 ticks per beat: a note at beat 0 for 1 beat, a later one at 1.5
/// crossing the 2-beat loop end, and the loop wrap.
#[test]
fn notes_loop_and_cross_the_loop_end() {
    let table = notes(2.0, &[[60.0, 0.0, 1.0, 0.5], [64.0, 1.5, 1.0, 1.0]]);
    let (state, on, off) = run(Some(&table), 2.0, &every_frame(10), 10);
    // Ticks 0..9: positions 0,1,2,3,0,1,2,3,0,1.
    let positions: Vec<f64> = state.iter().map(|s| s[2]).collect();
    assert_eq!(
        positions,
        [0.0, 0.5, 1.0, 1.5, 0.0, 0.5, 1.0, 1.5, 0.0, 0.5]
    );
    // 60 on at 0, off at 2; 64 on at 3, crossing the end, off at 5; but 60
    // starts again at 4 and takes over (last-note priority), ends at 6.
    assert_eq!(on, [0, 3, 4, 7, 8]);
    assert_eq!(off, [2, 6]);
    let keys: Vec<f64> = state.iter().map(|s| s[1]).collect();
    assert_eq!(
        keys,
        [60.0, 60.0, 60.0, 64.0, 60.0, 60.0, 60.0, 64.0, 60.0, 60.0]
    );
    let gates: Vec<f64> = state.iter().map(|s| s[0]).collect();
    assert_eq!(gates, [1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.0]);
}

/// Ticks counted from a `Trigger` and a `Set(n − 1)` on one frame are all
/// counted; notes starting within the frame merge into one `on`.
#[test]
fn dense_ticks_are_counted_and_merge_per_frame() {
    let table = notes(4.0, &[[60.0, 0.0, 0.25, 1.0], [62.0, 0.5, 0.25, 1.0]]);
    let ticks = [
        (0, EventPayload::Trigger),
        (0, EventPayload::Set(7.0)),
        (1, EventPayload::Trigger),
    ];
    let (state, on, off) = run(Some(&table), 4.0, &ticks, 2);
    // 8 ticks on frame 0: positions 0..7 (1.75 beats); note 60 at 0 for
    // 1 tick, note 62 at tick 2 for 1 tick: both ended within the frame.
    assert_eq!(state[0], [0.0, 62.0, 1.75]);
    assert_eq!((on, off), (vec![0], vec![0]));
    assert_eq!(state[1][2], 2.0);
}

/// A reset on a tick's frame applies first: that tick is position 0.
#[test]
fn reset_restarts_the_loop() {
    let table = notes(4.0, &[[60.0, 0.0, 4.0, 1.0]]);
    let mut seq = NoteSeq::default();
    seq.prepare(&context(48_000.0, 4, 1));
    let events = [
        Event {
            offset: 0,
            payload: EventPayload::Trigger,
        },
        Event {
            offset: 1,
            payload: EventPayload::Trigger,
        },
        Event {
            offset: 2,
            payload: EventPayload::Trigger,
        },
        Event {
            offset: 2,
            payload: EventPayload::Trigger,
        },
    ];
    let ends = [3, 4];
    let mut signals = vec![0.0; 5 * 4];
    let mut sinks = vec![EventSink::per_frame(16, 4); 2];
    seq.process(
        &Inputs::new(4, &[], &[1.0; 4], &events, &ends).with_table(Some(&table)),
        &mut Outputs::new(4, &mut signals, &mut sinks),
    );
    assert_eq!(signals[16..20], [0.0, 1.0, 0.0, 0.0]);
    let on: Vec<u32> = sinks[0].events().iter().map(|e| e.offset).collect();
    let off: Vec<u32> = sinks[1].events().iter().map(|e| e.offset).collect();
    assert_eq!((on, off), (vec![0, 2], vec![2]));
}

/// L2: a note whose start rounds to the loop's tick count (3.995 of 4
/// beats at 96 ppq: tick 384 = T) wraps to tick 0 of the next loop, from
/// the second loop on, lasting its ticks; notes starting at 0 take over
/// from it on that tick.
#[test]
fn a_note_rounding_to_the_loop_end_wraps_to_the_next_loop() {
    let table = notes(4.0, &[[64.0, 3.995, 0.25, 1.0]]);
    let (state, on, off) = run(Some(&table), 96.0, &every_frame(800), 800);
    // 384 ticks a loop; the note from tick 384 − 384 = 0 of each later
    // loop, for round(4.245·96) − 384 = 24 ticks.
    assert_eq!(on, [384, 768]);
    assert_eq!(off, [408, 792]);
    assert_eq!(state[384], [1.0, 64.0, 0.0]);
    assert_eq!(state[383][0], 0.0, "not in the first loop");

    let both = notes(4.0, &[[60.0, 0.0, 0.5, 1.0], [64.0, 3.995, 0.25, 1.0]]);
    let (state, on, _) = run(Some(&both), 96.0, &every_frame(400), 400);
    assert_eq!(on, [0, 384]);
    assert_eq!(state[384][1], 60.0, "the note at 0 takes over");
    assert_eq!(state[0][1], 60.0);
}

/// L1: `position` stays within the loop when `ppq` changes on a long
/// loop: `min(p, T − 1) / ppq` with the frame's `ppq`.
#[test]
fn the_position_stays_in_the_loop_when_ppq_changes() {
    let table = notes(8.0, &[[60.0, 0.0, 1.0, 1.0]]);
    let mut seq = NoteSeq::default();
    seq.prepare(&context(48_000.0, 3, 1));
    // 701 ticks on frame 0 (p = 700 of 768 at 96 ppq), none on frame 1
    // (ppq 1: T = 8), one on frame 2 (it wraps to 0).
    let events = [
        Event {
            offset: 0,
            payload: EventPayload::Trigger,
        },
        Event {
            offset: 0,
            payload: EventPayload::Set(700.0),
        },
        Event {
            offset: 2,
            payload: EventPayload::Trigger,
        },
    ];
    let ends = [3, 3];
    let mut signals = vec![0.0; 5 * 3];
    let mut sinks = vec![EventSink::per_frame(16, 3); 2];
    seq.process(
        &Inputs::new(3, &[], &[96.0, 1.0, 1.0], &events, &ends).with_table(Some(&table)),
        &mut Outputs::new(3, &mut signals, &mut sinks),
    );
    assert_eq!(signals[12..15], [700.0 / 96.0, 7.0, 0.0]);
}

/// Runs `frames` frames counting a tick on every frame, with `audition`
/// events; per frame (gate, key, velocity) and the on/off frames.
fn audition_run(
    table: Option<&Table>,
    audition: &[(u32, EventPayload)],
    frames: usize,
    block: usize,
) -> (Vec<[f64; 3]>, Vec<u64>, Vec<u64>) {
    let mut seq = NoteSeq::default();
    seq.prepare(&context(48_000.0, block, 1));
    let mut state = Vec::new();
    let (mut on, mut off) = (Vec::new(), Vec::new());
    let mut start = 0;
    while start < frames {
        let k = block.min(frames - start);
        let mut events: Vec<Event> = (0..k as u32)
            .map(|offset| Event {
                offset,
                payload: EventPayload::Trigger,
            })
            .collect();
        let ticks = events.len();
        events.extend(
            audition
                .iter()
                .filter(|(at, _)| (start..start + k).contains(&(*at as usize)))
                .map(|&(at, payload)| Event {
                    offset: at - start as u32,
                    payload,
                }),
        );
        let ends = [ticks, ticks, events.len()];
        let parameters = vec![4.0; k];
        let mut signals = vec![0.0; 5 * k];
        let mut sinks = vec![EventSink::per_frame(16, k); 2];
        for sink in &mut sinks {
            sink.start_call(k);
        }
        seq.process(
            &Inputs::new(k, &[], &parameters, &events, &ends).with_table(table),
            &mut Outputs::new(k, &mut signals, &mut sinks),
        );
        state.extend((0..k).map(|n| [signals[n], signals[k + n], signals[3 * k + n]]));
        let at = |sink: &EventSink| {
            sink.events()
                .iter()
                .map(|e| (start + e.offset as usize) as u64)
                .collect::<Vec<_>>()
        };
        on.extend(at(&sinks[0]));
        off.extend(at(&sinks[1]));
        start += k;
    }
    (state, on, off)
}

fn on(key: u8, velocity: f64) -> EventPayload {
    EventPayload::Set(audition_value(key, velocity, true))
}

fn off(key: u8) -> EventPayload {
    EventPayload::Set(audition_value(key, 0.0, false))
}

#[test]
fn audition_values_encode_key_and_velocity() {
    assert_eq!(audition_value(60, 1.0, true), 128.0 * 60.0 + 127.0);
    assert_eq!(audition_value(60, 0.5, true), 128.0 * 60.0 + 64.0);
    assert_eq!(
        audition_value(60, 0.0, true),
        128.0 * 60.0 + 1.0,
        "at least 1"
    );
    assert_eq!(audition_value(60, f64::NAN, true), 128.0 * 60.0 + 1.0);
    assert_eq!(audition_value(60, 9.0, false), 128.0 * 60.0);
    assert_eq!(audition_value(200, 1.0, true), 128.0 * 127.0 + 127.0);
    assert_eq!(read_audition(on(61, 1.0)), Some(Audition::On(61.0, 1.0)));
    assert_eq!(read_audition(off(61)), Some(Audition::Off(Some(61.0))));
    assert_eq!(
        read_audition(EventPayload::Trigger),
        Some(Audition::Off(None))
    );
    for x in [-1.0, 0.5, 128.0 * 128.0, f64::NAN, f64::INFINITY, 1e300] {
        assert_eq!(read_audition(EventPayload::Set(x)), None, "{x}");
    }
    let ramp = EventPayload::Ramp {
        to: 7000.0,
        frames: 2,
        curve: signal_core::Curve::Linear,
    };
    assert_eq!(read_audition(ramp), None);
}

/// A held audition note takes the voice from the pattern, the pattern's
/// notes under it are not heard, and after it the next pattern note
/// plays on time; a slide takes over legato; a note off of another key
/// is ignored.
#[test]
fn audition_takes_the_voice_while_held() {
    // 4 ticks a beat, a tick a frame: notes at frames 0 (2 frames), 4
    // (2) and 8 (2), loop 3 beats = 12 frames.
    let table = notes(
        3.0,
        &[
            [60.0, 0.0, 0.5, 0.5],
            [62.0, 1.0, 0.5, 0.5],
            [64.0, 2.0, 0.5, 0.5],
        ],
    );
    let audition = [
        (1, on(72, 1.0)),  // takes over from 60 (sounding since 0)
        (4, on(74, 0.25)), // a slide: 72 → 74, over the pattern's 62
        (5, off(72)),      // the slid-from key: ignored
        (6, off(74)),      // released
    ];
    let (state, on_at, off_at) = audition_run(Some(&table), &audition, 12, 12);
    let gates: Vec<f64> = state.iter().map(|s| s[0]).collect();
    let keys: Vec<f64> = state.iter().map(|s| s[1]).collect();
    assert_eq!(gates, [1., 1., 1., 1., 1., 1., 0., 0., 1., 1., 0., 0.]);
    assert_eq!(keys[..9], [60., 72., 72., 72., 74., 74., 74., 74., 64.]);
    assert_eq!(state[1][2], 1.0);
    assert_eq!(state[4][2], 32.0 / 127.0);
    // on: 60 at 0, 72 at 1 (off+on), 74 at 4 (off+on), 64 at 8; off at
    // 1, 4, the release at 6, 64's end at 10.
    assert_eq!(on_at, [0, 1, 4, 8]);
    assert_eq!(off_at, [1, 4, 6, 10]);
    // The same in calls of 1 and 5 frames.
    for block in [1, 5] {
        assert_eq!(
            audition_run(Some(&table), &audition, 12, block),
            (state.clone(), on_at.clone(), off_at.clone())
        );
    }
}

/// A press and release in one frame is an `on` then an `off`; a
/// `Trigger` ends any held key; values that are no note change nothing,
/// and without events the outputs are the pattern's alone.
#[test]
fn audition_edges_and_no_events() {
    let table = notes(4.0, &[[60.0, 0.0, 4.0, 1.0]]);
    let plain = audition_run(Some(&table), &[], 8, 8);
    let junk = [
        (2, EventPayload::Set(-3.0)),
        (2, EventPayload::Set(0.25)),
        (3, off(61)),
    ];
    assert_eq!(audition_run(Some(&table), &junk, 8, 8), plain);
    let (state, on_at, off_at) = audition_run(None, &[(2, on(50, 0.5)), (2, off(50))], 4, 4);
    assert_eq!((on_at, off_at), (vec![2], vec![2]));
    assert_eq!(state[2][0], 0.0);
    let (state, _, off_at) =
        audition_run(None, &[(1, on(50, 0.5)), (3, EventPayload::Trigger)], 5, 5);
    assert_eq!(
        state.iter().map(|s| s[0]).collect::<Vec<_>>(),
        [0., 1., 1., 0., 0.]
    );
    assert_eq!(off_at, [3]);
}

/// A pattern note starting on the frame of a release plays, on time:
/// `off` then `on`, the gate high, the pattern's key.
#[test]
fn a_pattern_note_on_the_release_frame_plays() {
    let table = notes(3.0, &[[60.0, 0.0, 0.5, 0.5], [62.0, 1.0, 0.5, 0.5]]);
    let audition = [(1, on(72, 1.0)), (4, off(72))];
    let (state, on_at, off_at) = audition_run(Some(&table), &audition, 8, 8);
    assert_eq!(state[3], [1.0, 72.0, 1.0]);
    assert_eq!(
        state[4],
        [1.0, 62.0, 0.5],
        "62 starts at 4, the release's frame"
    );
    assert_eq!(state[6][0], 0.0, "and ends after its 2 frames");
    assert_eq!(on_at, [0, 1, 4]);
    assert_eq!(off_at, [1, 4, 6]);
    for block in [1, 3] {
        assert_eq!(
            audition_run(Some(&table), &audition, 8, block),
            (state.clone(), on_at.clone(), off_at.clone())
        );
    }
}
