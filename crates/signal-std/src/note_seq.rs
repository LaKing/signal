//! `std.note_seq` (ADR 0028 §6): a monophonic note sequencer playing a
//! `notes` pattern, counting `std.transport`'s ticks or following a
//! position in beats (`std.playhead`, ADR 0033), with live notes merged in
//! from its `audition` input (ADR 0039).

use signal_core::{
    DirectPrimitive, Direction, Event, EventPayload, Feedthrough, Inputs, ModuleDescriptor,
    Outputs, PortKind, PrepareContext, Range, Table,
};

use crate::follow::{self, Motion};
use crate::pattern::{self, KEYS, NOTE_WIDTH};
use crate::{
    PPQ, SIGNAL_BOUND, event_port, ppq_at, round_half_up, signal_port, tick_count, triggered,
};

#[cfg(test)]
mod tests;

const TICK: usize = 0;

const RESET: usize = 1;

/// `audition`'s event input row (ADR 0039).
const AUDITION: usize = 2;

/// `follow`'s place among the descriptor's ports (for
/// [`Inputs::is_connected`]) and its signal input row.
const FOLLOW_PORT: usize = 2;

const FOLLOW: usize = 0;

const GATE: usize = 0;

const KEY: usize = 1;

const HZ: usize = 2;

const VELOCITY: usize = 3;

const POSITION: usize = 4;

const ON: usize = 0;

const OFF: usize = 1;

/// ADR 0044 §3: the poly output, every sounding key as note events.
const NOTES: usize = 2;

/// Its count of notes a reduction left out.
const DROPPED: usize = 5;

const PPQ_PARAMETER: usize = 0;

const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    type_name: "std.note_seq",
    doc: "Monophonic note sequencer: plays a `notes` pattern (pattern = \"<name>\"), counting transport ticks or following a position in beats (follow, from std.playhead); gate, key, hz, velocity, on/off events and a position playhead; loops over the pattern's length, last-note priority. Live notes on `audition` (events: Set(128·key + v), v the velocity in 1 to 127, starts a note, v = 0 or a Trigger ends it) take the voice while held.",
    ports: &[
        event_port("tick", Direction::In),
        event_port("reset", Direction::In),
        signal_port(
            "follow",
            Direction::In,
            PortKind::Control,
            Some("beats"),
            None,
        ),
        event_port("audition", Direction::In),
        signal_port(
            "gate",
            Direction::Out,
            PortKind::Gate,
            None,
            Some(Range { min: 0.0, max: 1.0 }),
        ),
        signal_port("key", Direction::Out, PortKind::Control, None, None),
        signal_port("hz", Direction::Out, PortKind::Frequency, Some("Hz"), None),
        signal_port(
            "velocity",
            Direction::Out,
            PortKind::Control,
            None,
            Some(Range { min: 0.0, max: 1.0 }),
        ),
        signal_port(
            "position",
            Direction::Out,
            PortKind::Control,
            Some("beats"),
            None,
        ),
        event_port("on", Direction::Out),
        event_port("off", Direction::Out),
        event_port("notes", Direction::Out),
        signal_port("dropped", Direction::Out, PortKind::Generic, None, None),
    ],
    parameters: &[PPQ],
    feedthrough: Feedthrough::Direct,
    sink: None,
    source: None,
    latency: None,
    reproducibility: signal_core::Reproducibility::BitExact,
    category: Some(crate::category::EVENT),
};

/// `std.note_seq`: plays the `notes` pattern its instance names
/// (`pattern = "<name>"`, `docs/project-format.md` §12) as one voice.
///
/// **Ports**
/// - `tick` (event in): `std.transport`'s `tick`. Counted by the `tick`
///   contract ([`Transport`](crate::Transport)): 1 per `Trigger`, *v* per
///   `Set(v)` (rounded half up, from 0 to 6400, the transport's largest);
///   `Ramp` counts nothing. So every
///   tick is counted, also when several share a frame.
/// - `reset` (event in, trigger): a frame with a `Trigger` ends the sounding
///   note (`off`) and makes the next tick position 0. It is applied before
///   the frame's ticks. Following a position, it is a seek (below): wire
///   `std.playhead.jump` into it so that every seek is one, a forward one
///   of less than a beat included.
/// - `follow` (signal in, beats; ADR 0033): a position to follow, such as
///   `std.playhead.position`. **Connected, it drives the sequencer instead
///   of `tick`** ("Following a position", below); a plan that connects both
///   `tick` and `follow` is refused. Unconnected, it changes nothing: the
///   ticks drive it exactly as without it.
/// - `gate` (signal out, 0 or 1): 1 while a note sounds.
/// - `key` (signal out): the key of the last note started (held after it
///   ends; 0 before the first).
/// - `hz` (signal out, Hz): `440·2^((key − 69)/12)` of that key (0 before
///   the first note).
/// - `velocity` (signal out, 0 to 1): that note's velocity (held; 0 before).
/// - `position` (signal out, beats): the current tick's place in the loop,
///   `min(p, T − 1) / ppq` with *T* and `ppq` of the frame (so a `ppq`
///   changed on a long loop never shows a place past the loop's end),
///   within ±1e6, for a playhead; 0 before the first tick and after a
///   reset.
/// - `on` (event out, trigger): on a frame where a note starts.
/// - `off` (event out, trigger): on a frame where the sounding note ends.
/// - `notes` (event out; ADR 0044 §3): **every** sounding key, chords
///   included, as note events (`Set(128·key + v)`, `v` the velocity in
///   127ths for an on, 0 for an off): each pattern note's on at its start
///   and off at its end, by the same tick or follow rules, without
///   priority; audition notes added as notes of their own (a key sounding
///   from both gets one on, its off once both ended). Within a frame the
///   offs come first, then the ons, each in key order; a note starting and
///   ending within one frame is not sent; a seek or a stop sends an off for
///   each pattern key sounding. A frame of more than 16 is reduced to its
///   end state: a `Trigger`, then an on for each key still sounding (at
///   most 15, latest start first, then highest key).
/// - `dropped` (signal out): the notes such a reduction left out, since
///   `prepare`, saturating at 2¹⁹ − 1.
///
/// **Parameters**
/// - `ppq` (generic, ticks per beat, integer, range `[1, 960]`, default 96):
///   must equal the transport's `ppq`; read on every frame with ticks.
///   Following a position it is not used.
///
/// **Feedthrough:** direct (a tick on frame *n* changes the outputs at *n*).
///
/// **Formula.** The pattern is the instance's table (`length` *L* beats;
/// notes by start, then key). With `ppq` = *q*, the loop has `T =
/// max(1, round_half_up(L·q))` ticks; position *p* counts ticks: the first
/// tick after `prepare` or a reset is *p* = 0, each later tick *p* + 1, back
/// to 0 at *T*. A note fires on the tick `s = round_half_up(start·q)` and
/// lasts `max(1, round_half_up((start + length)·q) − s)` ticks, counted
/// tick by tick, so a note crossing the loop end ends in the next loop. A
/// note starting just before the loop's end can round to `s = T`, the end
/// itself: it **wraps** to tick 0 of the next loop (as `std.step_seq8`'s
/// steps wrap, from the second loop on, before the notes starting at 0, so
/// those take priority over it), lasting the same ticks, so no note that
/// starts before `length` is lost. On
/// each tick, the sounding note ends first (its last tick passed), then the
/// notes starting at *p* start: **last-note priority**, the last of them (the
/// highest key) takes over the voice (`key`, `hz`, `velocity`, `on`) and the
/// gate stays high; a note it takes over from does not come back. Without a
/// table the loop is 1 beat and nothing plays.
///
/// **Frame resolution.** Outputs are per frame: `on` and `off` fire at most
/// once each per frame. When ticks are denser than frames (below 640 Hz at
/// 96 ppq), several notes starting within one frame merge into one `on`, the
/// last one's; the signals show the state at the end of the frame. When a
/// note both starts and ends within a frame, `on` comes before `off`;
/// otherwise `off` (of the note that ended) comes first.
///
/// **Live edits.** A changed pattern arrives as a new table at a swap frame
/// (ADR 0028 §4); the position, the sounding note and its remaining ticks
/// carry on. A shorter loop wraps on the next tick.
///
/// **Following a position** (ADR 0033). With `follow` connected, each frame
/// reads the position *x(n)* and compares it with the frame before
/// (`crate::follow`, `docs/module-contract.md` "Following a position"):
/// - **Forward** by at most one beat, the beats `[x(n − 1), x(n))` are
///   crossed: in order of their beat, the sounding note ends when its end
///   `S + length` (*S* its start beat) is at or before a note starting in
///   them, and each note whose start `S = m·L + start` (loop *m*, *L* the
///   pattern's `length`) lies in them starts, last-note priority as above;
///   then the sounding note ends if its end lies before *x(n)*. So a note
///   fires on the first frame whose position is past its start, exact in
///   beats (no ticks, no `ppq` rounding), and ends on the first frame past
///   its end; the loop wraps where the position crosses a multiple of *L*,
///   and a note crossing the loop's end ends in the next loop. A note
///   starts at most once: consecutive frames share their bound.
/// - **Not moving** (a stopped or held transport) fires nothing and ends
///   the sounding note: a stopped transport releases its note.
/// - **A seek** (a `reset`, which `std.playhead.jump` marks on every seek;
///   and, inferred from the motion, backwards, more than one beat forward,
///   more than 64 loops in one frame, the first frame after `prepare`, or a
///   swap that connected `follow`): nothing fires retroactively; the sounding
///   note ends (`off` on this frame), and the next frame resumes from the
///   new place: a note that starts exactly there fires, **a note that spans
///   it is not restarted** (it began before the place, so playing it would
///   mean starting a note late, cut at its start; the next note plays on
///   time). A transport playing backwards therefore plays nothing.
///
/// `position` then shows the place of *x(n)* in the loop, `x − ⌊x/L⌋·L`,
/// exact. The `ppq` parameter is not read. A swap that disconnects
/// `follow` ends the sounding note and goes on counting ticks from the tick
/// position it had.
///
/// **Audition** (ADR 0039). A frame's `audition` events apply after the
/// pattern's ticks or crossing of that frame, in their order on the port
/// (the engine's canonical order: by stamp, then source; determinism rule
/// 3). An audition note **takes the voice while it is held**: it starts as
/// a pattern note does (`key`, `hz`, `velocity`, `on`, the gate stays high;
/// a sounding note it takes over from ends, merged into the frame's `off`
/// and `on`), the pattern's notes starting while it is held do not sound,
/// and when it ends (`off`, the gate low) the pattern's note it took over
/// from, or one that started under it, does not come back: the next
/// pattern note plays on time, also one starting on the very frame of the
/// release (its `off`, then the pattern note's `on`, the gate staying high;
/// a key both pressed and released within one frame does not count as held
/// before it, so there the pattern's note is not taken back). A second audition note takes over from the
/// first (last-note priority, legato: a slide across the keys). The
/// pattern's position, loop and ticks go on underneath, unchanged; a
/// `reset` or a seek does not end an audition note. So an unconnected
/// `audition` (no events) leaves every output bit for bit as without it.
///
/// **Cost.** Ticks are processed one by one: a binary search over the notes
/// per tick, so a frame costs in proportion to the ticks it holds (the
/// transport puts at most ⌊bpm·ppq / (60·sr)⌋ + 1 on a frame: 1 at 48 kHz
/// up to 400 bpm and 960 ppq, 6400 at the lowest rate, 1 Hz). The count of one `Set` is capped at 6400, the
/// transport's largest, so the work per call stays bounded; driving `tick`
/// from another stream of large `Set` values (not a transport) is a misuse
/// that costs up to 6400 ticks' work per event (`module-contract.md`, "The
/// tick clock and the sequencers").
#[derive(Clone, Debug, Default)]
pub struct NoteSeq {
    /// The position in ticks, once counting.
    position: Option<u64>,
    /// The sounding note's ticks left.
    remaining: u64,
    /// Whether the position has wrapped since `prepare` or a reset: only
    /// then do notes wrapped from the loop's end start (there was no loop
    /// before the first).
    looped: bool,
    key: f64,
    hz: f64,
    velocity: f64,
    /// Following a position: the previous frame's, if any.
    last: Option<f64>,
    /// Following a position: the sounding note's end, in beats of the
    /// followed position.
    end: Option<f64>,
    /// Whether the call before followed a position: the first that counts
    /// ticks again ends every key the pattern left sounding.
    followed: bool,
    /// The held audition note: its key, hz and velocity (ADR 0039).
    held: Option<(f64, f64, f64)>,
    /// ADR 0044 §3: every sounding key, for `notes`.
    poly: crate::note_poly::Poly,
}

/// The `audition` value of a live note (ADR 0039): `128·key + v`, with `v`
/// the velocity in 127ths, rounded and kept within 1 to 127 for a note on
/// (a velocity that is not a number is 1), 0 for a note off. `key` is
/// clamped to [`KEYS`]. Sent as `Set(value)` to `std.note_seq.audition`.
pub fn audition_value(key: u8, velocity: f64, on: bool) -> f64 {
    let key = f64::from(key).clamp(KEYS.0, KEYS.1);
    let v = if on {
        let scaled = (velocity * 127.0).round();
        if scaled.is_nan() {
            1.0
        } else {
            scaled.clamp(1.0, 127.0)
        }
    } else {
        0.0
    };
    128.0 * key + v
}

/// One `audition` event, read.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Audition {
    /// Start a note: key, velocity (0 to 1].
    On(f64, f64),
    /// End the held note, if it has this key (`None`: any key).
    Off(Option<f64>),
}

/// Reads an `audition` event: `None` for a value that is no note.
fn read_audition(payload: EventPayload) -> Option<Audition> {
    match payload {
        EventPayload::Trigger => Some(Audition::Off(None)),
        EventPayload::Set(x) if x.is_finite() && x == x.trunc() && x >= 0.0 => {
            let key = (x / 128.0).trunc();
            let v = x - 128.0 * key;
            if !(KEYS.0..=KEYS.1).contains(&key) {
                return None;
            }
            Some(if v >= 1.0 {
                Audition::On(key, v / 127.0)
            } else {
                Audition::Off(Some(key))
            })
        }
        _ => None,
    }
}

/// The first note row (from 1) of the loop starting at beat `base` whose
/// start beat `base + start` is at least `from`.
fn first_from(table: &Table, base: f64, from: f64) -> usize {
    let at = |row: usize| base + table.row(row).first().copied().unwrap_or(0.0);
    let (mut lo, mut hi) = (1, table.rows());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if at(mid) < from {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// The first note row (from 1) whose start tick is at least `p`.
fn first_at(table: &Table, p: u64, ppq: f64) -> usize {
    let tick = |row: usize| round_half_up(table.row(row).first().copied().unwrap_or(0.0) * ppq);
    let (mut lo, mut hi) = (1, table.rows());
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if tick(mid) < p as f64 {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// The loop's length in ticks with `ppq`: `max(1, round_half_up(L·ppq))`
/// (1 beat without a table).
fn loop_ticks(table: Option<&Table>, ppq: f64) -> u64 {
    let length = table.map_or(1.0, |t| t.row(0).first().copied().unwrap_or(1.0));
    (round_half_up(length * ppq) as u64).max(1)
}

/// What one frame's ticks did.
#[derive(Default)]
struct Frame {
    started: bool,
    ended: bool,
}

impl NoteSeq {
    /// One tick: advance, end the sounding note if its time is up, start the
    /// notes at the new position.
    fn tick(&mut self, table: Option<&Table>, ppq: f64, frame: &mut Frame) {
        let loop_ticks = loop_ticks(table, ppq);
        let p = match self.position {
            Some(p) if p + 1 < loop_ticks => p + 1,
            Some(_) => {
                self.looped = true;
                0
            }
            None => 0,
        };
        self.position = Some(p);
        if self.remaining > 0 {
            self.remaining -= 1;
            if self.remaining == 0 {
                frame.ended = true;
            }
        }
        self.poly.tick();
        let Some(table) = table else {
            return;
        };
        // The notes starting on tick `at`, the last of them kept (and every
        // one of them for `notes`).
        let mut last = None;
        let poly = &mut self.poly;
        let mut starting = |at: u64| {
            let mut row = first_at(table, at, ppq);
            while let [start, len, key, velocity, hz] = *table.row(row) {
                if round_half_up(start * ppq) != at as f64 {
                    break;
                }
                let ticks =
                    (round_half_up((start + len) * ppq) - round_half_up(start * ppq)) as u64;
                poly.start(key, velocity, Some(ticks.max(1)), None);
                last = Some((start, len, key, velocity, hz));
                row += 1;
            }
        };
        // Notes rounding to the loop's end wrap to its first tick (from the
        // second loop on), before the notes starting there.
        if p == 0 && self.looped {
            starting(loop_ticks);
        }
        starting(p);
        if let Some((start, len, key, velocity, hz)) = last {
            let from = round_half_up(start * ppq);
            let to = round_half_up((start + len) * ppq);
            self.remaining = ((to - from) as u64).max(1);
            (self.key, self.hz, self.velocity) = (key, hz, velocity);
            frame.started = true;
        }
    }
}

impl NoteSeq {
    /// Whether a note sounds, counted in ticks or followed in beats.
    fn sounding(&self) -> bool {
        self.remaining > 0 || self.end.is_some()
    }

    /// Ends the sounding note, if any.
    fn silence(&mut self, frame: &mut Frame) {
        frame.ended |= self.sounding();
        self.remaining = 0;
        self.end = None;
    }

    /// Following a position: the beats `[from, to)` of a forward motion.
    fn cross(
        &mut self,
        table: Option<&Table>,
        period: f64,
        (from, to): (f64, f64),
        frame: &mut Frame,
    ) {
        if let Some(table) = table {
            for base in follow::loops(from, to, period) {
                let mut row = first_from(table, base, from);
                while let [start, len, key, velocity, hz] = *table.row(row) {
                    let at = base + start;
                    if at >= to {
                        break;
                    }
                    self.poly.end_until(at, true);
                    self.poly.start(key, velocity, None, Some(at + len));
                    if self.end.is_some_and(|end| end <= at) {
                        // An `off` only for a note that sounded when the
                        // frame began: one that started and ended within
                        // this frame is merged into its `on`.
                        frame.ended |= !frame.started;
                        self.end = None;
                    }
                    self.end = Some(at + len);
                    (self.key, self.hz, self.velocity) = (key, hz, velocity);
                    frame.started = true;
                    row += 1;
                }
            }
        }
        self.poly.end_until(to, false);
        if self.end.is_some_and(|end| end < to) {
            frame.ended = true;
            self.end = None;
        }
    }

    /// `process` with `follow` connected.
    fn follow(&mut self, inputs: &Inputs<'_>, outputs: &mut Outputs<'_>, table: Option<&Table>) {
        let positions = inputs.signal(FOLLOW);
        self.followed = true;
        let period =
            follow::period(table.map_or(1.0, |t| t.row(0).first().copied().unwrap_or(1.0)));
        let (mut next_reset, mut next_audition) = (0, 0);
        for n in 0..inputs.frames() {
            let now = positions.get(n).copied().unwrap_or(0.0);
            let mut frame = Frame::default();
            self.poly.begin_frame();
            // ADR 0037 §6: a swap that gave `follow` other sources (another
            // transport) is a seek on its first frame, as a reset is.
            let rewired = n == 0 && inputs.sources_changed(FOLLOW_PORT);
            let motion = if triggered(inputs.events(RESET), &mut next_reset, n) || rewired {
                Motion::Seek
            } else {
                follow::motion(self.last, now, period)
            };
            match motion {
                Motion::Seek | Motion::Still => {
                    self.silence(&mut frame);
                    self.poly.silence();
                }
                Motion::Forward { from, to } => self.cross(table, period, (from, to), &mut frame),
            }
            self.last = now.is_finite().then_some(now);
            self.audition(inputs.events(AUDITION), &mut next_audition, n, &mut frame);
            let position = follow::place(now, period).clamp(-SIGNAL_BOUND, SIGNAL_BOUND);
            self.write(outputs, n, &frame, position);
        }
    }

    /// Frame `n`'s `audition` events, after the pattern's (ADR 0039): a
    /// held note owns the voice; the pattern's note it took over from, or
    /// one starting under it, is ended without a word.
    fn audition(&mut self, events: &[Event], next: &mut usize, n: usize, frame: &mut Frame) {
        // What the pattern did on this frame, for a release on it.
        let (pattern, pattern_note) = (frame.started, (self.key, self.hz, self.velocity));
        let held_before = self.held.is_some();
        if let Some(note) = self.held {
            // Held since an earlier frame: what the pattern did here is not heard.
            *frame = Frame::default();
            (self.key, self.hz, self.velocity) = note;
        }
        let mut owned = held_before;
        while let Some(event) = events.get(*next) {
            if event.offset as usize > n {
                break;
            }
            *next += 1;
            if event.offset as usize != n {
                continue;
            }
            match read_audition(event.payload) {
                Some(Audition::On(key, velocity)) => {
                    self.poly.audition_on(key, velocity);
                    // A note that sounded when the frame began ends here; one
                    // that started within it is merged into this `on`.
                    if (self.sounding() || self.held.is_some()) && !frame.started {
                        frame.ended = true;
                    }
                    let note = (key, pattern::hz(key), velocity);
                    self.held = Some(note);
                    (self.key, self.hz, self.velocity) = note;
                    frame.started = true;
                    owned = true;
                }
                Some(Audition::Off(key)) => {
                    self.poly.audition_off(key);
                    if let Some((held, ..)) = self.held
                        && key.is_none_or(|k| k == held)
                    {
                        self.held = None;
                        frame.ended = true;
                    }
                }
                None => {}
            }
        }
        if held_before && self.held.is_none() && pattern && self.sounding() {
            // Released on the frame a pattern note starts (and still sounds):
            // that note plays, on time; the release's `off` comes first.
            (self.key, self.hz, self.velocity) = pattern_note;
            frame.started = true;
        } else if owned {
            self.remaining = 0;
            self.end = None;
        }
    }

    /// Frame `n`'s events and signals.
    fn write(&mut self, outputs: &mut Outputs<'_>, n: usize, frame: &Frame, position: f64) {
        self.poly.end_frame(outputs, NOTES, n);
        if let Some(out) = outputs.signal(DROPPED).get_mut(n) {
            *out = self.poly.dropped as f64;
        }
        let sounding = self.sounding() || self.held.is_some();
        match (frame.ended, frame.started) {
            (true, true) if sounding => {
                push(outputs, OFF, n);
                push(outputs, ON, n);
            }
            (true, true) => {
                push(outputs, ON, n);
                push(outputs, OFF, n);
            }
            (true, false) => push(outputs, OFF, n),
            (false, true) => push(outputs, ON, n),
            (false, false) => {}
        }
        let values = [
            f64::from(u8::from(sounding)),
            self.key,
            self.hz,
            self.velocity,
            position,
        ];
        for (port, value) in [GATE, KEY, HZ, VELOCITY, POSITION].into_iter().zip(values) {
            if let Some(out) = outputs.signal(port).get_mut(n) {
                *out = value;
            }
        }
    }
}

fn push(outputs: &mut Outputs<'_>, port: usize, n: usize) {
    if let Some(sink) = outputs.events(port) {
        sink.push(Event {
            offset: u32::try_from(n).unwrap_or(u32::MAX),
            payload: EventPayload::Trigger,
        });
    }
}

impl DirectPrimitive for NoteSeq {
    fn describe() -> ModuleDescriptor {
        DESCRIPTOR
    }

    fn prepare(&mut self, _ctx: &PrepareContext) {
        self.reset();
    }

    fn reset(&mut self) {
        *self = NoteSeq::default();
    }

    fn process(&mut self, inputs: &Inputs<'_>, outputs: &mut Outputs<'_>) {
        let table = inputs.table().filter(|t| t.width() == NOTE_WIDTH);
        if inputs.is_connected(FOLLOW_PORT) {
            return self.follow(inputs, outputs, table);
        }
        // Counting ticks. A note followed in beats (before a swap that
        // disconnected `follow`) ends on the first frame.
        self.last = None;
        let left = std::mem::take(&mut self.followed);
        let followed = self.end.take().is_some();
        let ticks = inputs.events(TICK);
        let (mut next_tick, mut next_reset, mut next_audition) = (0, 0, 0);
        for n in 0..inputs.frames() {
            let ppq = ppq_at(inputs.parameter(PPQ_PARAMETER), n) as f64;
            let mut frame = Frame {
                ended: followed && n == 0,
                ..Frame::default()
            };
            self.poly.begin_frame();
            if left && n == 0 {
                self.poly.silence();
            }
            if triggered(inputs.events(RESET), &mut next_reset, n) {
                frame.ended |= self.remaining > 0;
                self.remaining = 0;
                self.position = None;
                self.looped = false;
                self.poly.silence();
            }
            while let Some(event) = ticks.get(next_tick) {
                if event.offset as usize > n {
                    break;
                }
                if event.offset as usize == n {
                    for _ in 0..tick_count(event.payload) {
                        self.tick(table, ppq, &mut frame);
                    }
                }
                next_tick += 1;
            }
            self.audition(inputs.events(AUDITION), &mut next_audition, n, &mut frame);
            let position = self.position.map_or(0.0, |p| {
                let last = loop_ticks(table, ppq) - 1;
                (p.min(last) as f64 / ppq).clamp(-SIGNAL_BOUND, SIGNAL_BOUND)
            });
            self.write(outputs, n, &frame, position);
        }
    }
}
