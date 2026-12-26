//! MIDI control input (ADR 0057 §1, §3, §4): a `midi` slot's values from a
//! MIDI byte stream, in safe Rust. The bytes come from CoreMIDI's thread
//! (`signal-audio/src/midi_in.rs`, the audited FFI module) through a ring;
//! [`MidiState`] reads them (running status included) into the slot's
//! named values, and [`MidiSource`], an [`InputSource`], hands those to the
//! engine at the start of each block and holds them, so a session records
//! what was read and a replay is exact.
//!
//! The names a `midi` slot may capture ([`MIDI_NAMES`]): `note_gate`,
//! `note_key`, `note_velocity` (the last note held, a key on its channel, last-note priority:
//! releasing it returns to the one held before), `cc0` … `cc127` (0–1),
//! `bend` (−1–1), and from a MIDI clock (24 ticks a quarter note)
//! `clock_position` (beats since its start), `clock_running` (0/1) and
//! `clock_tempo` (bpm, from the ticks of the last beat).
//!
//! A clock's Start is a block boundary: [`MidiWriter`] hands the values as
//! they stand after it, then a barrier, so the source's next read applies
//! the restarted position alone and the read after it the first tick. A
//! Start and its first tick read in one block would look like a jump back
//! to that tick, a seek to a follower (ADR 0033 §3), and the downbeat would
//! not play.
//!
//! The gate's turns are kept apart the same way: a note pressed and released
//! (or released and pressed again) between two reads is a gate in one block
//! and none in the next, never lost.

use std::collections::VecDeque;
use std::time::Instant;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::inputs::InputSource;

/// The fixed names a `midi` slot captures, besides `cc0` … `cc127`.
pub const MIDI_NAMES: [&str; 7] = [
    "note_gate",
    "note_key",
    "note_velocity",
    "bend",
    "clock_position",
    "clock_running",
    "clock_tempo",
];

/// Whether `name` is a value a `midi` slot can capture.
pub fn is_midi_name(name: &str) -> bool {
    MIDI_NAMES.contains(&name)
        || name
            .strip_prefix("cc")
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| n < 128 && name == format!("cc{n}"))
}

/// A value's place in [`MidiState::values`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Gate,
    Key,
    Velocity,
    Bend,
    Position,
    Running,
    Tempo,
    Cc(u8),
}

fn value_of(name: &str) -> Option<Value> {
    Some(match name {
        "note_gate" => Value::Gate,
        "note_key" => Value::Key,
        "note_velocity" => Value::Velocity,
        "bend" => Value::Bend,
        "clock_position" => Value::Position,
        "clock_running" => Value::Running,
        "clock_tempo" => Value::Tempo,
        cc => Value::Cc(
            cc.strip_prefix("cc")?
                .parse()
                .ok()
                .filter(|n: &u8| *n < 128)?,
        ),
    })
}

/// The most notes held at once that the state remembers (older ones drop).
const HELD: usize = 16;

/// What a MIDI stream has said so far, and the slot's values from it.
#[derive(Clone, Debug)]
pub struct MidiState {
    names: Vec<Value>,
    /// The slot's values, in its order.
    pub values: Vec<f32>,
    status: u8,
    data: [u8; 2],
    have: usize,
    /// The notes held, oldest first: (channel, key, velocity). A note is
    /// its key on its channel: releasing it on one channel leaves the
    /// same key held on another.
    held: Vec<(u8, u8, u8)>,
    ticks: u64,
    running: bool,
    /// When the last beat's first tick came (control thread only: a tempo).
    beat_started: Option<Instant>,
}

impl MidiState {
    /// The state of a slot capturing `names` (each a [`MIDI_NAMES`] or
    /// `cc<n>` name; any other reads 0).
    pub fn new(names: &[String]) -> MidiState {
        let names = names
            .iter()
            .map(|n| value_of(n).unwrap_or(Value::Cc(255)))
            .collect::<Vec<_>>();
        let values = vec![0.0; names.len()];
        MidiState {
            names,
            values,
            status: 0,
            data: [0; 2],
            have: 0,
            held: Vec::with_capacity(HELD),
            ticks: 0,
            running: false,
            beat_started: None,
        }
    }

    fn set(&mut self, which: Value, value: f32) {
        for (name, slot) in self.names.iter().zip(&mut self.values) {
            if *name == which {
                *slot = value;
            }
        }
    }

    /// Lets every note held go: the device that would release them is gone.
    fn release_all(&mut self) {
        self.held.clear();
        self.status = 0;
        self.have = 0;
        self.note_values();
    }

    fn note_values(&mut self) {
        match self.held.last().copied() {
            Some((_, key, velocity)) => {
                self.set(Value::Gate, 1.0);
                self.set(Value::Key, f32::from(key));
                self.set(Value::Velocity, f32::from(velocity) / 127.0);
            }
            None => self.set(Value::Gate, 0.0),
        }
    }

    /// Reads one byte of the stream at `now` (for the clock's tempo).
    pub fn byte(&mut self, byte: u8, now: Instant) {
        if byte >= 0xF8 {
            self.realtime(byte, now);
            return;
        }
        if byte & 0x80 != 0 {
            // A status byte; system common messages cancel running status.
            self.status = if byte < 0xF0 { byte } else { 0 };
            self.have = 0;
            return;
        }
        if self.status == 0 {
            return;
        }
        if let Some(slot) = self.data.get_mut(self.have) {
            *slot = byte;
        }
        self.have += 1;
        let needed = match self.status & 0xF0 {
            0xC0 | 0xD0 => 1,
            _ => 2,
        };
        if self.have < needed {
            return;
        }
        self.have = 0;
        let [a, b] = self.data;
        let channel = self.status & 0x0F;
        match self.status & 0xF0 {
            0x90 if b > 0 => {
                self.held.retain(|&(c, key, _)| (c, key) != (channel, a));
                if self.held.len() == HELD {
                    self.held.remove(0);
                }
                self.held.push((channel, a, b));
                self.note_values();
            }
            0x80 | 0x90 => {
                self.held.retain(|&(c, key, _)| (c, key) != (channel, a));
                self.note_values();
            }
            0xB0 => self.set(Value::Cc(a), f32::from(b) / 127.0),
            0xE0 => {
                let raw = i32::from(a) | (i32::from(b) << 7);
                self.set(Value::Bend, ((raw - 8192) as f32 / 8192.0).clamp(-1.0, 1.0));
            }
            _ => {}
        }
    }

    fn realtime(&mut self, byte: u8, now: Instant) {
        match byte {
            // Clock: 24 ticks a quarter note, counted while running.
            0xF8 if self.running => {
                if self.ticks.is_multiple_of(24) {
                    if let Some(start) = self.beat_started {
                        let seconds = now.duration_since(start).as_secs_f64();
                        // Ticks a late thread took together are no tempo.
                        if (BEAT_SECONDS.0..=BEAT_SECONDS.1).contains(&seconds) {
                            self.set(Value::Tempo, (60.0 / seconds) as f32);
                        }
                    }
                    self.beat_started = Some(now);
                }
                self.ticks += 1;
                self.set(Value::Position, self.ticks as f32 / 24.0);
            }
            // Start: from the beginning.
            0xFA => {
                self.ticks = 0;
                self.running = true;
                self.beat_started = None;
                self.set(Value::Position, 0.0);
                self.set(Value::Running, 1.0);
            }
            // Continue: from where it stopped.
            0xFB => {
                self.running = true;
                self.beat_started = None;
                self.set(Value::Running, 1.0);
            }
            0xFC => {
                self.running = false;
                self.set(Value::Running, 0.0);
            }
            _ => {}
        }
    }
}

/// The beats a clock's tempo is read from, in seconds: 1000 to 6 bpm.
const BEAT_SECONDS: (f64, f64) = (0.06, 10.0);

/// In a source's ring, the end of what one read applies.
const BARRIER: u16 = u16::MAX;
/// The same between two turns of the gate: nothing to end when the read has
/// applied nothing (the turn before was read already), so a note is never
/// a block late.
const TURN: u16 = u16::MAX - 1;

/// The most blocks waiting for the ring ([`MidiWriter::cut`]): past it the
/// oldest goes, so a source nobody reads takes no memory without end.
const BLOCKS: usize = 64;

/// A `midi` slot's control-thread end and its audio-thread end, for a slot
/// capturing `names`.
pub fn midi_channel(names: &[String]) -> (MidiWriter, MidiSource) {
    let (tx, rx) = RingBuffer::new(4096);
    let state = MidiState::new(names);
    let source = MidiSource {
        rx,
        values: vec![0.0; names.len()],
    };
    let last = state.values.clone();
    let gate = state.names.iter().position(|n| *n == Value::Gate);
    (
        MidiWriter {
            state,
            before: last.clone(),
            last,
            blocks: VecDeque::new(),
            gate,
            turned: false,
            tx,
        },
        source,
    )
}

/// The control thread's end of a `midi` slot: reads the bytes into a
/// [`MidiState`] and hands each value that changed to the [`MidiSource`].
/// What a full ring refuses stays pending and goes with the next call.
pub struct MidiWriter {
    state: MidiState,
    /// The values the source was handed.
    last: Vec<f32>,
    /// Values the ring has not taken whole, each with a barrier after them:
    /// a restart, or a gate before it turned again, stays a block of its
    /// own however late the ring takes it (the review of 4d37bf8), and what
    /// came after waits behind it.
    blocks: VecDeque<(Vec<f32>, u16)>,
    /// Where the gate is among the values, if it is captured.
    gate: Option<usize>,
    /// The gate turned since the last barrier.
    turned: bool,
    /// The values before the byte being read.
    before: Vec<f32>,
    tx: Producer<(u16, f32)>,
}

impl MidiWriter {
    /// Reads `bytes`, received at `now`, and hands what changed; a Start
    /// hands the values at it, then a barrier.
    pub fn bytes(&mut self, bytes: impl IntoIterator<Item = u8>, now: Instant) {
        for byte in bytes {
            self.before.copy_from_slice(&self.state.values);
            self.state.byte(byte, now);
            self.gate_turned();
            if byte == 0xFA {
                self.cut(self.state.values.clone(), BARRIER);
            }
        }
        self.flush();
    }

    /// Lets every note held go (a device was unplugged with a key down).
    pub fn release_all(&mut self) {
        self.before.copy_from_slice(&self.state.values);
        self.state.release_all();
        self.gate_turned();
        self.flush();
    }

    /// The gate's second turn since the last barrier puts one before it:
    /// whatever the source has read of the first, it reads that turn.
    fn gate_turned(&mut self) {
        let at = |values: &[f32]| self.gate.and_then(|g| values.get(g)).copied();
        if at(&self.before) == at(&self.state.values) {
            return;
        }
        if self.turned {
            self.cut(self.before.clone(), TURN);
        }
        self.turned = true;
    }

    /// Ends a block with `values` and `barrier`: what follows waits for the read after.
    fn cut(&mut self, values: Vec<f32>, barrier: u16) {
        if self.blocks.len() == BLOCKS {
            self.blocks.pop_front();
        }
        self.blocks.push_back((values, barrier));
        self.turned = false;
        self.flush();
    }

    /// Hands the waiting blocks, each with its barrier, then each value
    /// that changed; a value counts as handed only once the ring took it,
    /// so a full ring delays a change (a release too) but never loses it.
    fn flush(&mut self) {
        while let Some((block, barrier)) = self.blocks.front() {
            if !hand(&mut self.tx, block, &mut self.last) || self.tx.push((*barrier, 0.0)).is_err()
            {
                return;
            }
            self.blocks.pop_front();
        }
        hand(&mut self.tx, &self.state.values, &mut self.last);
    }
}

/// Pushes each of `values` that differs from `last` (updating it), until
/// the ring refuses one; whether all went.
fn hand(tx: &mut Producer<(u16, f32)>, values: &[f32], last: &mut [f32]) -> bool {
    for (i, (value, before)) in values.iter().zip(last).enumerate() {
        if value.to_bits() != before.to_bits() {
            if tx.push((i as u16, *value)).is_err() {
                return false;
            }
            *before = *value;
        }
    }
    true
}

/// The audio thread's end of a `midi` slot: the values the control thread
/// computed, applied at the start of each read (up to a barrier) and held.
pub struct MidiSource {
    rx: Consumer<(u16, f32)>,
    values: Vec<f32>,
}

impl InputSource for MidiSource {
    fn read(&mut self, out: &mut [f32], _offset: usize) -> usize {
        let mut applied = false;
        while let Ok((index, value)) = self.rx.pop() {
            if index == BARRIER || (index == TURN && applied) {
                break;
            }
            if index == TURN {
                continue;
            }
            applied = true;
            if let Some(slot) = self.values.get_mut(usize::from(index)) {
                *slot = value;
            }
        }
        let width = self.values.len().max(1);
        for frame in out.chunks_exact_mut(width) {
            frame.copy_from_slice(&self.values);
        }
        out.len() / width
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|n| (*n).to_owned()).collect()
    }

    fn feed(state: &mut MidiState, bytes: &[u8]) {
        let now = Instant::now();
        for &b in bytes {
            state.byte(b, now);
        }
    }

    #[test]
    fn the_names_are_the_vocabulary_and_the_controllers() {
        assert!(is_midi_name("note_gate") && is_midi_name("cc0") && is_midi_name("cc127"));
        assert!(!is_midi_name("cc128") && !is_midi_name("cc07") && !is_midi_name("volume"));
    }

    #[test]
    fn notes_hold_the_last_and_return_to_the_one_before() {
        let mut s = MidiState::new(&names(&["note_gate", "note_key", "note_velocity"]));
        feed(&mut s, &[0x90, 60, 127]);
        assert_eq!(s.values, [1.0, 60.0, 1.0]);
        // Running status: a second note without its status byte.
        feed(&mut s, &[64, 64]);
        assert_eq!(s.values[1], 64.0);
        feed(&mut s, &[0x80, 64, 0]);
        assert_eq!(s.values[..2], [1.0, 60.0], "back to the note held before");
        feed(&mut s, &[0x90, 60, 0]);
        assert_eq!(s.values[0], 0.0, "a note-on of velocity 0 is a release");
    }

    #[test]
    fn a_release_on_one_channel_keeps_the_key_held_on_another() {
        let mut s = MidiState::new(&names(&["note_gate", "note_key"]));
        feed(&mut s, &[0x90, 60, 100, 0x91, 60, 100]);
        feed(&mut s, &[0x80, 60, 0]);
        assert_eq!(s.values, [1.0, 60.0], "still held on channel 2");
        feed(&mut s, &[0x81, 60, 0]);
        assert_eq!(s.values[0], 0.0);
    }

    #[test]
    fn controllers_and_bend_are_scaled() {
        let mut s = MidiState::new(&names(&["cc1", "cc74", "bend"]));
        feed(&mut s, &[0xB0, 1, 127, 74, 0, 0xE0, 0, 64]);
        assert_eq!(s.values, [1.0, 0.0, 0.0]);
        feed(&mut s, &[0xE0, 0x7F, 0x7F]);
        assert!((s.values[2] - 1.0).abs() < 1e-3);
        // A clock byte inside a message does not break it.
        feed(&mut s, &[0xB0, 74, 0xF8, 64]);
        assert!((s.values[1] - 64.0 / 127.0).abs() < 1e-6);
    }

    #[test]
    fn a_clock_is_a_position_a_running_gate_and_a_tempo() {
        let mut s = MidiState::new(&names(&["clock_position", "clock_running", "clock_tempo"]));
        let t0 = Instant::now();
        s.byte(0xFA, t0);
        assert_eq!(s.values[..2], [0.0, 1.0]);
        // 48 ticks, half a second a beat: 120 bpm.
        for i in 0..49u64 {
            s.byte(0xF8, t0 + Duration::from_micros(i * 500_000 / 24));
        }
        assert!((s.values[0] - 49.0 / 24.0).abs() < 1e-6);
        assert!((s.values[2] - 120.0).abs() < 0.5, "tempo {}", s.values[2]);
        s.byte(0xFC, t0);
        assert_eq!(s.values[1], 0.0);
        s.byte(0xF8, t0);
        assert!(
            (s.values[0] - 49.0 / 24.0).abs() < 1e-6,
            "stopped: no ticks counted"
        );
    }

    #[test]
    fn a_start_and_its_first_tick_are_read_in_two_blocks() {
        let (mut writer, mut source) = midi_channel(&names(&["clock_position"]));
        let now = Instant::now();
        let mut out = [9.0f32; 4];
        writer.bytes([0xFA, 0xF8, 0xF8, 0xFC], now);
        source.read(&mut out, 0);
        assert_eq!(out, [0.0; 4], "the first tick waits for the next block");
        source.read(&mut out, 0);
        assert_eq!(out, [2.0 / 24.0; 4]);
        // A restart from a later place: 2/24, then 0, then the first tick.
        writer.bytes([0xFA, 0xF8], now);
        source.read(&mut out, 0);
        assert_eq!(out, [0.0; 4], "the restart is read alone");
        source.read(&mut out, 0);
        assert_eq!(out, [1.0 / 24.0; 4]);
        source.read(&mut out, 0);
        assert_eq!(out, [1.0 / 24.0; 4], "held");
    }

    /// A change the full ring refused goes with a later call: a note
    /// played while the ring is full sounds once it drains, and so does
    /// its release.
    #[test]
    fn a_full_ring_delays_a_change_but_never_loses_it() {
        let (mut writer, mut source) = midi_channel(&names(&["cc1", "note_gate"]));
        let now = Instant::now();
        let mut out = [9.0f32; 2];
        for i in 0..5000u32 {
            writer.bytes([0xB0, 1, (i % 2) as u8], now);
        }
        writer.bytes([0x90, 60, 100], now);
        while source.rx.pop().is_ok() {}
        writer.bytes([], now);
        source.read(&mut out, 0);
        assert_eq!(out[1], 1.0, "the note held");
        for i in 0..5000u32 {
            writer.bytes([0xB0, 1, (i % 2) as u8], now);
        }
        writer.bytes([0x80, 60, 0, 0xFA], now);
        while source.rx.pop().is_ok() {}
        writer.bytes([], now);
        source.read(&mut out, 0);
        assert_eq!(out[1], 0.0, "the release arrives");
        assert!(source.rx.is_empty(), "and the Start's barrier after it");
    }

    /// The review of 4d37bf8: a Start and its first tick arriving while the
    /// ring is full still reach the source as a block at the restarted
    /// position, then the tick.
    #[test]
    fn a_start_behind_a_full_ring_keeps_its_downbeat() {
        let (mut writer, mut source) = midi_channel(&names(&["cc1", "clock_position"]));
        let now = Instant::now();
        let mut out = [9.0f32; 2];
        writer.bytes([0xFA, 0xF8, 0xF8, 0xFC], now);
        while source.rx.pop().is_ok() {}
        for i in 0..5000u32 {
            writer.bytes([0xB0, 1, (i % 2) as u8], now);
        }
        writer.bytes([0xFA, 0xF8], now);
        while source.rx.pop().is_ok() {}
        writer.bytes([], now);
        source.read(&mut out, 0);
        assert_eq!(out[1], 0.0, "the restart, a block of its own");
        source.read(&mut out, 0);
        assert_eq!(out[1], 1.0 / 24.0, "then the first tick");
    }

    /// The gate as each read of a block hears it.
    fn gates(source: &mut MidiSource, reads: usize) -> Vec<f32> {
        (0..reads)
            .map(|_| {
                let mut out = [0.0; 1];
                source.read(&mut out, 0);
                out[0]
            })
            .collect()
    }

    /// The audits of 2026-12-15 (P17): a note pressed and released between
    /// two blocks was lost; in one poll or in two, it is a gate now, and a
    /// note alone is heard at the next block, never one later.
    #[test]
    fn a_note_shorter_than_a_block_is_a_gate() {
        let now = Instant::now();
        let (on, off) = ([0x90, 60, 100], [0x80, 60, 0]);
        let (mut writer, mut source) = midi_channel(&names(&["note_gate"]));
        writer.bytes(on.into_iter().chain(off), now);
        assert_eq!(gates(&mut source, 3), [1.0, 0.0, 0.0]);
        writer.bytes(on, now);
        writer.bytes(off, now);
        writer.bytes(on, now);
        assert_eq!(gates(&mut source, 4), [1.0, 0.0, 1.0, 1.0]);
        // Read in between: each turn at once.
        writer.bytes(off, now);
        assert_eq!(gates(&mut source, 1), [0.0]);
        writer.bytes(on, now);
        assert_eq!(gates(&mut source, 1), [1.0]);
        // Unplugged with the key down.
        writer.release_all();
        assert_eq!(gates(&mut source, 1), [0.0]);
        writer.bytes(on, now);
        assert_eq!(gates(&mut source, 1), [1.0]);
    }
}
