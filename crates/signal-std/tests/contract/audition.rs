//! ADR 0039: `std.note_seq`'s `audition` notes merged into the voice, both
//! counting ticks and following a position (with a stop, a seek on `reset`
//! and a reverse), in calls of 1, 7 and 256 frames: `process` allocates and
//! frees nothing, and the output is the same in every partition.

use signal_contract::alloc_counter::Guard;
use signal_core::{
    DirectPrimitive, Event, EventPayload, EventSink, Inputs, Outputs, PrepareContext, RngStream,
    Table,
};
use signal_std::pattern::compile_notes;
use signal_std::{NoteSeq, audition_value};

const FRAMES: usize = 4096;

/// The audition timeline: presses, a slide, a stray note off, a press
/// and release on one frame, a `Trigger` release, junk values.
fn auditions() -> Vec<(usize, EventPayload)> {
    let on = |key, velocity| EventPayload::Set(audition_value(key, velocity, true));
    let off = |key| EventPayload::Set(audition_value(key, 0.0, false));
    vec![
        (100, on(72, 0.8)),
        (300, on(74, 0.4)),
        (301, off(72)),
        (700, off(74)),
        (1100, on(48, 1.0)),
        (1150, off(48)),
        (2000, on(50, 0.6)),
        (2000, off(50)),
        (2500, on(55, 0.9)),
        (2600, EventPayload::Set(-1.0)),
        (2600, EventPayload::Set(0.5)),
        (3100, EventPayload::Trigger),
        (3600, on(57, 0.3)),
        (3900, off(57)),
    ]
}

fn positions() -> Vec<f64> {
    let mut p = 0.0;
    (0..FRAMES)
        .map(|n| {
            match n {
                1000..1200 => {}
                2000 => p = 3.5,
                3500.. => p -= 1.0 / 512.0,
                _ => p += 1.0 / 256.0,
            }
            p
        })
        .collect()
}

/// Every output over the timeline in calls of `block`; following a
/// position when `follow`, else a tick every frame.
fn run(table: &Table, follow: bool, block: usize) -> (Vec<u64>, Vec<u64>) {
    let mut seq = NoteSeq::default();
    seq.prepare(&PrepareContext {
        sample_rate: 48_000.0,
        max_frames: 256,
        rng: RngStream::derive(1, &"/a".parse().unwrap()),
        lent: None,
        generation: 0,
    });
    let positions = positions();
    let auditions = auditions();
    let mut connected = [false; 16];
    connected[2] = follow;
    let mut out = vec![0.0; 5 * 256];
    let mut sinks = vec![EventSink::per_frame(16, 256); 2];
    let (mut seen, mut events) = (Vec::new(), Vec::new());
    let mut start = 0;
    while start < FRAMES {
        let k = block.min(FRAMES - start);
        let local = |n: usize| (n - start) as u32;
        let mut input: Vec<Event> = Vec::new();
        if !follow {
            input.extend((start..start + k).map(|n| Event {
                offset: local(n),
                payload: EventPayload::Trigger,
            }));
        }
        let ticks = input.len();
        if follow {
            input.extend((start..start + k).filter(|&n| n == 2000).map(|n| Event {
                offset: local(n),
                payload: EventPayload::Trigger,
            }));
        }
        let resets = input.len();
        input.extend(
            auditions
                .iter()
                .filter(|(n, _)| (start..start + k).contains(n))
                .map(|&(n, payload)| Event {
                    offset: local(n),
                    payload,
                }),
        );
        let ends = [ticks, resets, input.len()];
        let params = vec![96.0; k];
        let follow_in = if follow {
            &positions[start..start + k]
        } else {
            &[][..]
        };
        for sink in &mut sinks {
            sink.start_call(k);
        }
        let inputs = Inputs::new(k, follow_in, &params, &input, &ends)
            .with_table(Some(table))
            .with_connected(&connected);
        let guard = Guard::start();
        seq.process(&inputs, &mut Outputs::new(k, &mut out[..5 * k], &mut sinks));
        let counts = guard.counts();
        drop(guard);
        assert!(counts.is_zero(), "{counts:?}");
        for i in 0..k {
            seen.extend((0..5).map(|r| out[r * k + i].to_bits()));
        }
        for (port, sink) in sinks.iter_mut().enumerate() {
            events.extend(
                sink.events()
                    .iter()
                    .map(|e| ((start as u64 + u64::from(e.offset)) << 8) | port as u64),
            );
            sink.clear();
        }
        start += k;
    }
    events.sort_unstable();
    (seen, events)
}

#[test]
fn auditions_allocate_nothing_and_ignore_the_partition() {
    let notes = Table::new(
        4,
        vec![
            60.0, 0.0, 0.5, 1.0, 62.0, 0.75, 1.0, 0.5, 64.0, 2.0, 0.25, 0.8, 65.0, 3.5, 1.0, 1.0,
        ],
    )
    .unwrap();
    let notes = compile_notes(&[4.0], &notes).unwrap();
    for follow in [false, true] {
        let reference = run(&notes, follow, 256);
        // The auditions are heard: key 72 sounds from frame 100.
        assert_eq!(f64::from_bits(reference.0[100 * 5 + 1]), 72.0, "{follow}");
        for block in [1, 7] {
            assert_eq!(run(&notes, follow, block), reference, "{follow} {block}");
        }
    }
}
