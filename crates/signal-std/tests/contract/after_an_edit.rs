//! The audit of 2026-12-26: a live edit keeps an instance's state, and what
//! that state holds must fit what the edit left.

use signal_core::{
    DirectPrimitive, Event, EventPayload, EventSink, Inputs, Outputs, PrepareContext, RngStream,
    Table,
};
use signal_std::pattern::compile_notes;
use signal_std::{Markov, NoteSeq};

fn context() -> PrepareContext {
    PrepareContext {
        sample_rate: 48_000.0,
        max_frames: 256,
        rng: RngStream::derive(1, &"/a".parse().unwrap()),
        lent: None,
        generation: 0,
    }
}

#[test]
fn a_sequencer_that_loses_its_transport_leaves_no_key_sounding() {
    // A pad over the whole loop, a short note after it: when `follow`
    // goes, the short one has ended and only the pad sounds.
    let notes = Table::new(4, vec![48.0, 0.0, 3.5, 1.0, 60.0, 0.5, 0.25, 1.0]).unwrap();
    let notes = compile_notes(&[4.0], &notes).unwrap();
    let mut seq = NoteSeq::default();
    seq.prepare(&context());
    let mut out = vec![0.0; 6 * 256];
    let mut sinks = vec![EventSink::per_frame(16, 256); 3];
    let mut sent = Vec::new();
    let positions: Vec<f64> = (0..256).map(|n| f64::from(n) / 128.0).collect();
    for follow in [true, false] {
        let mut connected = [false; 16];
        connected[2] = follow;
        let position = if follow { &positions[..] } else { &[][..] };
        let params = vec![96.0; 256];
        for sink in &mut sinks {
            sink.start_call(256);
        }
        let inputs = Inputs::new(256, position, &params, &[], &[0, 0, 0])
            .with_table(Some(&notes))
            .with_connected(&connected);
        seq.process(&inputs, &mut Outputs::new(256, &mut out, &mut sinks));
        sent.extend(sinks[2].events().iter().map(|e| match e.payload {
            EventPayload::Set(v) => v,
            _ => -1.0,
        }));
        for sink in &mut sinks {
            sink.clear();
        }
    }
    // The pad on, the note on and off, then the pad's off.
    let ends = sent.iter().filter(|v| *v % 128.0 == 0.0).count();
    assert_eq!((sent.len(), ends), (4, 2), "{sent:?}");
    assert_eq!(sent.last(), Some(&(128.0 * 48.0)));
}

#[test]
fn a_chain_cut_short_starts_over_from_a_state_it_no_longer_has() {
    // Each state moves to the next: cumulative weights and their total.
    let long = Table::new(
        4,
        vec![0.0, 1.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0],
    )
    .unwrap();
    let short = Table::new(3, vec![0.0, 1.0, 1.0, 1.0, 1.0, 1.0]).unwrap();
    let mut chain = Markov::default();
    chain.prepare(&context());
    let mut run = |table: &Table, steps: &[Event]| {
        let mut out = vec![0.0; 8];
        let mut sinks = vec![EventSink::per_frame(16, 8)];
        sinks[0].start_call(8);
        let ends = [steps.len(); 2];
        let inputs = Inputs::new(8, &[], &[], steps, &ends).with_table(Some(table));
        chain.process(&inputs, &mut Outputs::new(8, &mut out, &mut sinks));
        (out, sinks[0].events().len())
    };
    let step = |offset| Event {
        offset,
        payload: EventPayload::Trigger,
    };
    assert_eq!(run(&long, &[step(1), step(2)]).0[7], 2.0);
    let (out, changes) = run(&short, &[step(4)]);
    assert_eq!(out, [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0]);
    assert_eq!(changes, 2, "the start over and the step");
}
