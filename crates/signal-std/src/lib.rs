//! Signal standard library: the M1 primitives (oscillators, envelope, math,
//! shaper, filter, delay, LFO, noise, transport, audio out) and the M2 core
//! primitives (band-limited oscillator, TPT filters, ADSR, lag, fractional
//! delay, mixing, math and event utilities). Every primitive
//! passes the contract suite (`docs/module-contract.md`, `docs/realtime-rules.md`,
//! ADR 0002, 0016) and follows `docs/dsp-conventions.md`: f64 throughout, `libm`
//! for every transcendental function (ADR 0007), everything rate-dependent
//! derived from the sample rate in `prepare`.
//!
//! [`register`] adds every type to a [`Registry`] under its `std.*` name:
//!
//! | Type | Primitive | Class | Category |
//! |---|---|---|---|
//! | `std.sine_osc` | [`SineOsc`] | direct | `generator` |
//! | `std.exp_env` | [`ExpEnv`] | direct | `envelope` |
//! | `std.mul` | [`Mul`] | direct | `core` |
//! | `std.add` | [`Add`] | direct | `core` |
//! | `std.tanh_shaper` | [`TanhShaper`] | direct | `filter` |
//! | `std.dc_block` | [`DcBlock`] | direct | `filter` |
//! | `std.unit_delay` | [`UnitDelay`] | state-output | `core` |
//! | `std.lfo` | [`Lfo`] | direct | `generator` |
//! | `std.noise` | [`Noise`] | direct | `generator` |
//! | `std.transport` | [`Transport`] | direct | `event` |
//! | `std.audio_out` | [`AudioOut`] | direct, audio sink | `io` |
//! | `std.audio_tap` | [`AudioTap`] | direct, the tap of `std.audio_out` (ADR 0035 §3) | `io` |
//! | `std.audio_in` | [`AudioIn`] | direct source, a device slot's stereo capture side (ADR 0038 §7) | `io` |
//! | `std.audio_in_mono` | [`AudioInMono`] | direct source, a device slot's mono capture side | `io` |
//! | `std.audio_in_pass`, `std.audio_in_mono_pass`, `std.device_in_pass1` … `std.device_in_pass64` | [`AudioInPass`], [`AudioInMonoPass`], `source_pass::DeviceInPass` | direct, a capture side inside another project: its outputs are its inputs `<out>_in`, which the host wires (ADR 0038 §7) | `io` |
//! | `std.audio_out_mono`, `std.audio_out_quad`, `std.audio_out_5_1`, `std.audio_out_7_1` | [`AudioOutMono`], [`AudioOutQuad`], [`AudioOut51`], [`AudioOut71`] | direct, the audio sinks of ADR 0038 §2's other layouts | `io` |
//! | `std.audio_tap_mono`, `std.audio_tap_quad`, `std.audio_tap_5_1`, `std.audio_tap_7_1` | [`AudioTapMono`], [`AudioTapQuad`], [`AudioTap51`], [`AudioTap71`] | direct, their taps (ADR 0035 §3) | `io` |
//! | `std.spectrum512`, `std.spectrum2048` | [`Spectrum`] | direct, a windowed magnitude spectrum as a vector of N/2 bins with its peak (ADR 0055) | `analysis` |
//! | `std.latency_probe` | [`LatencyProbe`] | direct, a click out and its return found: a round trip in frames (ADR 0055) | `analysis` |
//! | `std.meter` | [`Meter`] | direct, bars, sections and phrases from a position in beats, with their start events (ADR 0056) | `event` |
//! | `std.markov` | [`Markov`] | direct, a seeded state machine stepping by a chain pattern's weights (ADR 0056) | `event` |
//! | `std.sampler` | [`Sampler`] | direct, plays a sample pattern (a WAV) on a trigger at a rate, looping or not (ADR 0056) | `generator` |
//! | `std.data_out1` … `std.data_out64` | `data_out::DataOut` | direct, a data slot's sink (`SinkKind::Data`, inputs `c1…cN`; ADR 0057) | `io` |
//! | `std.control_in1` … `std.control_in64` | `control_in::ControlIn` | direct source, a control slot's values (`SourceKind::Data`, outputs `c1…cN`; ADR 0057) | `io` |
//! | `std.device_in1` … `std.device_in64` | `device_in::DeviceIn` | direct source, a discrete capture side (`SourceKind::Audio`, outputs `c1…cN`; ADR 0038 §2) | `io` |
//! | `std.device_out1` … `std.device_out64`, `std.device_out_tap1` … `std.device_out_tap64` | [`device_out::DeviceOut`], [`device_out::DeviceOutTap`] | direct, a discrete layout's sink (inputs `c1…cN`) and its tap (ADR 0038 §2) | `io` |
//! | `std.osc` | [`Osc`] | direct | `generator` |
//! | `std.svf` | [`Svf`] | direct | `filter` |
//! | `std.onepole` | [`OnePole`] | direct | `filter` |
//! | `std.adsr` | [`Adsr`] | direct | `envelope` |
//! | `std.lag` | [`Lag`] | direct | `filter` |
//! | `std.delay` | [`Delay`] | state-output | `delay` |
//! | `std.mix` | [`Mix`] | direct | `core` |
//! | `std.pan` | [`Pan`] | direct | `core` |
//! | `std.gain` | [`Gain`] | direct | `core` |
//! | `std.sub` | [`Sub`] | direct | `core` |
//! | `std.min` | [`Min`] | direct | `core` |
//! | `std.max` | [`Max`] | direct | `core` |
//! | `std.abs` | [`Abs`] | direct | `core` |
//! | `std.scale` | [`Scale`] | direct | `core` |
//! | `std.clamp` | [`Clamp`] | direct | `core` |
//! | `std.sample_hold` | [`SampleHold`] | direct | `event` |
//! | `std.edge` | [`Edge`] | direct | `event` |
//! | `std.clock_div` | [`ClockDiv`] | direct | `event` |
//! | `std.merge` | [`Merge`] | direct | `event` |
//! | `std.step_seq` | [`StepSeq`] | direct | `event` |
//! | `std.string` | [`StringModel`] | direct | `physical` |
//! | `std.modal` | [`Modal`] | direct | `physical` |
//! | `std.mass_spring` | [`MassSpring`] | direct | `physical` |
//! | `std.exciter` | [`Exciter`] | direct | `physical` |
//! | `std.count` | [`Count`] | direct (the event bridge) | `event` |
//! | `std.voice_alloc` | [`VoiceAlloc`] | direct, a polyphonic slot's allocator (ADR 0044 §4) | `event` |
//! | `std.particles` | [`Particles`] | direct, divisor 800 | `visual` |
//! | `std.mesh2d` | [`Mesh2d`]`<false>` | direct, divisor 800 | `visual` |
//! | `std.mesh2d_audio` | [`Mesh2d`]`<true>` | direct | `physical` |
//! | `std.body2d` | [`Body2d`] | direct, divisor 800 | `visual` |
//! | `std.div` | [`Div`] | direct | `core` |
//! | `std.neg` | [`Neg`] | direct | `core` |
//! | `std.mod` | [`Mod`] | direct | `core` |
//! | `std.fract` | [`Fract`] | direct | `core` |
//! | `std.floor` | [`Floor`] | direct | `core` |
//! | `std.round` | [`Round`] | direct | `core` |
//! | `std.sign` | [`Sign`] | direct | `core` |
//! | `std.sqrt` | [`Sqrt`] | direct | `core` |
//! | `std.exp` | [`Exp`] | direct | `core` |
//! | `std.log` | [`Log`] | direct | `core` |
//! | `std.pow` | [`Pow`] | direct | `core` |
//! | `std.sin` | [`Sin`] | direct | `core` |
//! | `std.cos` | [`Cos`] | direct | `core` |
//! | `std.tan` | [`Tan`] | direct | `core` |
//! | `std.tanh` | [`Tanh`] | direct | `core` |
//! | `std.atan2` | [`Atan2`] | direct | `core` |
//! | `std.sin_cycles` | [`SinCycles`] | direct | `core` |
//! | `std.const` | [`Const`] | direct | `core` |
//! | `std.sample_rate` | [`SampleRate`] | direct | `core` |
//! | `std.frames` | [`Frames`] | direct | `core` |
//! | `std.compare` | [`Compare`] | direct | `core` |
//! | `std.select` | [`Select`] | direct | `core` |
//! | `std.and` | [`And`] | direct | `core` |
//! | `std.or` | [`Or`] | direct | `core` |
//! | `std.not` | [`Not`] | direct | `core` |
//! | `std.phasor` | [`Phasor`] | direct | `core` |
//! | `std.counter` | [`Counter`] | direct | `core` |
//! | `std.integrator` | [`Integrator`] | direct | `core` |
//! | `std.buffer1k`, `std.buffer64k`, `std.buffer1m` | [`Buffer`]`<C>` | direct | `core` |
//! | `std.latch` | [`Latch`] | direct | `core` |
//! | `std.to_events` | [`ToEvents`] | direct | `core` |
//! | `std.route` | [`Route`] | direct | `core` |
//! | `std.random` | [`Random`] | direct | `core` |
//! | `std.note_seq` | [`NoteSeq`] | direct, takes a `notes` pattern | `event` |
//! | `std.step_seq8` | [`StepSeq8`] | direct, takes a `steps` pattern | `event` |
//! | `std.ladder` | [`Ladder`] | direct | `filter` |
//! | `std.pack<N>` | [`Pack`]`<N>` | direct | `core` |
//! | `std.unpack<N>` | [`Unpack`]`<N>` | direct | `core` |
//! | `std.index<N>` | [`Index`]`<N>` | direct | `core` |
//! | `std.reduce<N>` | [`Reduce`]`<N>` | direct | `core` |
//! | `std.vadd<N>` | [`Vadd`]`<N>` | direct | `core` |
//! | `std.vmul<N>` | [`Vmul`]`<N>` | direct | `core` |
//! | `std.table<N>` | [`Table`]`<N>` | direct | `core` |
//! | `std.biquad` | [`Biquad`] | direct | `filter` |
//! | `std.comb` | [`Comb`] | direct | `delay` |
//! | `std.allpass_delay` | [`AllpassDelay`] | direct | `delay` |
//! | `std.fdn_reverb` | [`FdnReverb`] | direct | `delay` |
//! | `std.fm_op` | [`FmOp`] | direct | `generator` |
//! | `std.wavetable` | [`Wavetable`] | direct | `generator` |
//! | `std.playhead` | [`Playhead`] | direct | `event` |
//! | `std.prefer` | [`Prefer`] | direct | `core` |
//! | `std.tanh_shaper_os8` | [`TanhShaperOs8`] | direct | `filter` |
//!
//! The seven `<N>` types are one type per width N of [`VECTOR_WIDTHS`] (2, 4, 8, 16,
//! 64, 256, 1024), named with the width as a suffix: `std.pack4`,
//! `std.reduce1024`, `std.table16`.
//!
//! Every type carries its palette group ([`category`]; ADR 0027 §1), which
//! `signal modules --category` filters by. The M2.10 core arithmetic,
//! functions, constants and rate, and comparison and selection (from
//! `std.div` on) are total: finite inputs give finite outputs, each edge case
//! documented with the type's formula (`docs/module-contract.md`, "The
//! standard library"). Their results are clamped to ±1e6 ([`SIGNAL_BOUND`],
//! the engine's magnitude bound, `docs/semantics.md` §7), so a core
//! primitive never faults on its own. Core set II (M2.10-2, from
//! `std.phasor` on: state, memory, value events, randomness and vectors)
//! keeps every output and every emitted value within the same bound.
//!
//! The M2.8 physical models (`std.string`, `std.modal`, `std.mass_spring`,
//! `std.exciter`) document their equations and are checked against analytic
//! results in their unit tests. Their decay times are T60s in seconds
//! (`decay_s`).
//!
//! The M2.8-7 visual-rate physics (`std.particles`, `std.mesh2d`,
//! `std.body2d`) run at [`VISUAL_DIVISOR`] and output vectors for
//! `<signal-canvas>`. A type above divisor 1 cannot have event ports
//! (`docs/semantics.md` §16), so their events come through [`Count`]
//! (operator decision operator-request:007, a deviation from the M2.8-7
//! wording "emit and impulse events": the visual types take `std.count`
//! readings ([`BRIDGE_ROWS`] rows) instead of event ports;
//! `docs/module-contract.md` "Events into divided-rate types"). `std.mesh2d_audio` is the same membrane at divisor 1,
//! with an event input and an audio pickup.
//!
//! The M2.10 native DSP primitives (ADR 0027 §3: filters with modulated
//! coefficients, band-limited and FM oscillators, reverb cores) are
//! `std.biquad`, `std.comb`, `std.allpass_delay`, `std.fdn_reverb`,
//! `std.fm_op` and `std.wavetable`. Each rustdoc gives the formula, its
//! source, and why it stays bounded at every setting.
//!
//! `std.tanh_shaper_os8` (M3, promoted from the lab after the verdict of
//! 2026-10-23, `experiments/m3-tanh-aliasing/`) is `std.tanh_shaper`'s
//! saturation at 8× the rate, with the same ports and parameter: far less
//! aliasing, at 73.8125 frames of delay and an output that overshoots 1. Its
//! resampling filters are [`oversample`].
//!
//! Musical time (tempo, beats) lives here, in [`Transport`] (counted ticks)
//! and [`Playhead`] (a position signal, ADR 0033), never in the core
//! (ADR 0003).

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

mod add;
mod adsr;
mod arith;
mod audio_in;
mod audio_layouts;
mod audio_out;
mod audio_tap;
mod biquad;
mod body2d;
mod bridge;
pub mod category;
mod clock_div;
mod comb;
mod constant;
mod control_in;
mod count;
mod data_out;
mod dc_block;
mod delay;
mod device_in;
pub mod device_out;
mod edge;
mod events;
mod exciter;
mod exp_env;
mod fdn;
mod fm_op;
mod follow;
mod function;
mod gain;
mod ladder;
mod lag;
mod latency_probe;
mod lfo;
mod line;
mod logic;
mod markov;
mod mass_spring;
mod math;
mod memory;
mod merge;
mod mesh2d;
mod meter;
mod mix;
mod modal;
mod mul;
mod noise;
mod note_poly;
mod note_seq;
mod onepole;
mod osc;
pub mod oversample;
mod pan;
mod particles;
pub mod pattern;
mod playhead;
mod prefer;
mod random;
mod sample_hold;
mod sampler;
mod sine_osc;
mod source_pass;
mod spectrum;
mod state;
mod step_seq;
mod step_seq8;
mod string;
mod svf;
mod tanh_shaper;
mod tanh_shaper_os8;
mod transport;
mod unit_delay;
mod vector;
mod voice_alloc;
mod wavetable;

#[cfg(test)]
mod testing;

pub use add::Add;
pub use adsr::Adsr;
pub use arith::{Div, Floor, Fract, Mod, Neg, Round, Sign};
pub use audio_in::{AudioIn, AudioInMono};
pub use audio_layouts::{
    AudioOut51, AudioOut71, AudioOutMono, AudioOutQuad, AudioTap51, AudioTap71, AudioTapMono,
    AudioTapQuad,
};
pub use audio_out::AudioOut;
pub use audio_tap::AudioTap;
pub use biquad::Biquad;
pub use body2d::Body2d;
pub use bridge::BRIDGE_ROWS;
pub use clock_div::ClockDiv;
pub use comb::{AllpassDelay, Comb};
pub use constant::{Const, Frames, SampleRate};
pub use count::Count;
pub use dc_block::DcBlock;
pub use delay::Delay;
pub use edge::Edge;
pub use events::{Latch, Route, ToEvents};
pub use exciter::Exciter;
pub use exp_env::ExpEnv;
pub use fdn::FdnReverb;
pub use fm_op::FmOp;
pub use function::{Atan2, Cos, Exp, Log, Pow, Sin, SinCycles, Sqrt, Tan, Tanh};
pub use gain::Gain;
pub use ladder::Ladder;
pub use lag::Lag;
pub use latency_probe::LatencyProbe;
pub use lfo::Lfo;
pub use logic::{And, Compare, Not, Or, Select};
pub use markov::Markov;
pub use mass_spring::MassSpring;
pub use math::{Abs, Clamp, Max, Min, Scale, Sub};
pub use memory::{BUFFER_CAPACITIES, Buffer, Buffer1k, Buffer1m, Buffer64k, Table};
pub use merge::Merge;
pub use mesh2d::Mesh2d;
pub use meter::Meter;
pub use mix::Mix;
pub use modal::Modal;
pub use mul::Mul;
pub use noise::Noise;
pub use note_seq::{NoteSeq, audition_value};
pub use onepole::OnePole;
pub use osc::Osc;
pub use pan::Pan;
pub use particles::Particles;
pub use playhead::Playhead;
pub use prefer::Prefer;
pub use random::Random;
pub use sample_hold::SampleHold;
pub use sampler::Sampler;
pub use sine_osc::SineOsc;
pub use source_pass::{AudioInMonoPass, AudioInPass};
pub use spectrum::Spectrum;
pub use state::{Counter, Integrator, Phasor};
pub use step_seq::StepSeq;
pub use step_seq8::StepSeq8;
pub use string::StringModel;
pub use svf::Svf;
pub use tanh_shaper::TanhShaper;
pub use tanh_shaper_os8::TanhShaperOs8;
pub use transport::Transport;
pub use unit_delay::UnitDelay;
pub use vector::{Index, Pack, Reduce, Unpack, VECTOR_WIDTHS, Vadd, Vmul};
pub use voice_alloc::{MAX_VOICES, VoiceAlloc};
pub use wavetable::Wavetable;

use signal_core::{
    Combine, Direction, Event, EventPayload, Outputs, ParameterDescriptor, PortDescriptor,
    PortKind, PortShape, Range, RateDivisor, Snap, ValueLabel,
};

mod catalogue;
#[cfg(test)]
mod tests;

pub use catalogue::{COST_NS, register};

/// The engine's magnitude bound, 10⁶ (`docs/semantics.md` §7): a signal output
/// beyond it in magnitude is a `magnitude` fault, which mutes the instance
/// for the run. The core types (ADR 0027 §1) clamp every result that could
/// grow beyond it to `±SIGNAL_BOUND`, so a core primitive never faults on its
/// own; `std.const`'s range and the `scale` and `clamp` parameters are
/// bounded by it too.
pub(crate) const SIGNAL_BOUND: f64 = 1e6;

/// Decaying state whose magnitude falls below this is set to exactly 0
/// (`docs/dsp-conventions.md`, "Denormals").
pub(crate) const FLUSH_THRESHOLD: f64 = 1e-9;

/// `round_half_up(x) = ⌊x + ½⌋`, the one rounding rule for converting time to
/// frames (`docs/dsp-conventions.md`).
pub(crate) fn round_half_up(x: f64) -> f64 {
    libm::floor(x + 0.5)
}

/// The fractional part `x − ⌊x⌋` for finite `x`: in `[0, 1)`, except that the
/// subtraction rounds to exactly 1 for a tiny negative `x` (e.g. `−1e−20`).
/// The oscillators use it as is; `std.fract` (`arith::fraction`) maps that 1
/// to the largest double below 1.
pub(crate) fn fract(x: f64) -> f64 {
    x - libm::floor(x)
}

/// `sin(2π·cycles)`: the output of a phase given in cycles.
pub(crate) fn sine_of_cycles(cycles: f64) -> f64 {
    libm::sin(std::f64::consts::TAU * cycles)
}

/// The value of `values` at `index`, or `fallback` if there is none.
pub(crate) fn at(values: &[f64], index: usize, fallback: f64) -> f64 {
    values.get(index).copied().unwrap_or(fallback)
}

/// The default ticks per beat of `std.transport`'s `tick` and of the
/// sequencers that count them (ADR 0028 §5).
pub(crate) const DEFAULT_PPQ: f64 = 96.0;

/// The most ticks per beat.
pub(crate) const MAX_PPQ: f64 = 960.0;

/// The `ppq` parameter (ticks per beat, integer, `[1, 960]`, default 96) of
/// `std.transport` and of the sequencers, which must equal the transport's.
pub(crate) const PPQ: ParameterDescriptor = parameter(
    "ppq",
    PortKind::Generic,
    Some("ticks/beat"),
    1.0,
    MAX_PPQ,
    DEFAULT_PPQ,
    Combine::Add,
);

/// `ppq` read at `index`: rounded half up into `[1, 960]` (NaN reads as 1).
pub(crate) fn ppq_at(values: &[f64], index: usize) -> u64 {
    (round_half_up(at(values, index, DEFAULT_PPQ)).clamp(1.0, MAX_PPQ) as u64).max(1)
}

/// The most ticks one `Set` on a sequencer's `tick` counts for: the
/// transport's largest `Set(n − 1)`. A frame holds at most ⌊R⌋ + 1 ticks,
/// R = bpm·ppq / (60·sr) ≤ 400·960 / 60 = 6400 at the lowest rate (1 Hz),
/// so the transport's count is always exact, and a `Set` from any other
/// source costs at most this many steps of a sequencer's work (16 events a
/// frame at most): bounded work per call (`docs/realtime-rules.md`).
pub(crate) const MAX_TICKS_PER_EVENT: u64 = 6400;

/// The ticks one event of a `tick` stream stands for: `std.transport`'s
/// `tick` contract (ADR 0028 §5) is that each frame holding *n* ≥ 1 ticks
/// carries a `Trigger` and, when *n* > 1, a `Set(n − 1)`, so a counter adds
/// 1 for a `Trigger` and *v* (rounded half up, at least 0, at most
/// [`MAX_TICKS_PER_EVENT`]) for a `Set(v)`; a `Ramp` counts nothing.
pub(crate) fn tick_count(payload: EventPayload) -> u64 {
    match payload {
        EventPayload::Trigger => 1,
        EventPayload::Set(v) if v.is_finite() => {
            round_half_up(v).clamp(0.0, MAX_TICKS_PER_EVENT as f64) as u64
        }
        _ => 0,
    }
}

/// Whether `events` (sorted by offset) hold a `Trigger` on frame `n`. `next`
/// is the index of the first event not yet consumed; call this for
/// increasing `n`, starting with `next = 0`. `Set` and `Ramp` events are
/// skipped, and several triggers on one frame count once.
pub(crate) fn triggered(events: &[Event], next: &mut usize, n: usize) -> bool {
    let mut triggered = false;
    while let Some(event) = events.get(*next) {
        if event.offset as usize > n {
            break;
        }
        triggered |= event.offset as usize == n && event.payload == EventPayload::Trigger;
        *next += 1;
    }
    triggered
}

/// Pushes one `Trigger` on frame `n` of event output `port`.
pub(crate) fn push_trigger(outputs: &mut Outputs<'_>, port: usize, n: usize) {
    if let Some(sink) = outputs.events(port) {
        sink.push(Event {
            offset: u32::try_from(n).unwrap_or(u32::MAX),
            payload: EventPayload::Trigger,
        });
    }
}

/// The rate divisor of the visual-rate types (M2.8-7): 60 Hz at 48 kHz,
/// 120 Hz at 96 kHz. A type's rate is fixed by its descriptor, so the visual
/// types run at this divisor at every master rate.
pub const VISUAL_DIVISOR: u32 = 800;

/// `d` as a divisor (1 for 0, which no caller passes).
const fn divisor(d: u32) -> RateDivisor {
    match RateDivisor::new(d) {
        Some(d) => d,
        None => RateDivisor::ONE,
    }
}

/// A port of any shape at rate divisor `d`.
pub(crate) const fn port_at(
    name: &'static str,
    direction: Direction,
    shape: PortShape,
    d: u32,
    kind: PortKind,
    unit: Option<&'static str>,
    range: Option<Range>,
) -> PortDescriptor {
    PortDescriptor {
        name,
        direction,
        shape,
        rate: divisor(d),
        kind,
        unit,
        range,
    }
}

/// A parameter at rate divisor `d`.
#[allow(clippy::too_many_arguments)]
pub(crate) const fn parameter_at(
    name: &'static str,
    d: u32,
    kind: PortKind,
    unit: Option<&'static str>,
    min: f64,
    max: f64,
    default: f64,
    combine: Combine,
) -> ParameterDescriptor {
    ParameterDescriptor {
        name,
        kind,
        rate: divisor(d),
        unit,
        range: Range { min, max },
        default,
        combine,
        values: None,
        snap: signal_core::Snap::Nearest,
    }
}

/// A master-rate signal port.
pub(crate) const fn signal_port(
    name: &'static str,
    direction: Direction,
    kind: PortKind,
    unit: Option<&'static str>,
    range: Option<Range>,
) -> PortDescriptor {
    PortDescriptor {
        name,
        direction,
        shape: PortShape::Signal,
        rate: RateDivisor::ONE,
        kind,
        unit,
        range,
    }
}

/// A master-rate event port carrying triggers.
pub(crate) const fn event_port(name: &'static str, direction: Direction) -> PortDescriptor {
    PortDescriptor {
        name,
        direction,
        shape: PortShape::Events,
        rate: RateDivisor::ONE,
        kind: PortKind::Trigger,
        unit: None,
        range: None,
    }
}

/// A master-rate parameter.
pub(crate) const fn parameter(
    name: &'static str,
    kind: PortKind,
    unit: Option<&'static str>,
    min: f64,
    max: f64,
    default: f64,
    combine: Combine,
) -> ParameterDescriptor {
    ParameterDescriptor {
        name,
        kind,
        rate: RateDivisor::ONE,
        unit,
        range: Range { min, max },
        default,
        combine,
        values: None,
        snap: signal_core::Snap::Nearest,
    }
}

/// `parameter` with a value set (ADR 0043): a discrete parameter whose
/// allowed values are `values`, each named; its range spans them.
pub(crate) const fn choice(
    parameter: ParameterDescriptor,
    values: &'static [ValueLabel],
) -> ParameterDescriptor {
    ParameterDescriptor {
        values: Some(values),
        ..parameter
    }
}

/// `choice` read as `x > 0` (ADR 0043, [`Snap::Positive`]): an off/on
/// parameter whose `process` takes anything positive as on.
pub(crate) const fn choice_positive(
    parameter: ParameterDescriptor,
    values: &'static [ValueLabel],
) -> ParameterDescriptor {
    ParameterDescriptor {
        values: Some(values),
        snap: Snap::Positive,
        ..parameter
    }
}

/// The entry of `values` a discrete parameter's effective value `x` selects
/// (ADR 0043): what `process` reads it as, by the same rule that snaps a
/// value in a file or a live edit ([`signal_core::snap_value`]).
pub(crate) fn chosen(values: &[ValueLabel], snap: Snap, x: f64) -> f64 {
    signal_core::snap_value(values, snap, x)
}

/// An entry of a value set.
pub(crate) const fn named(value: f64, label: &'static str) -> ValueLabel {
    ValueLabel { value, label }
}

/// ADR 0043: the range of a generic value parameter (`std.const`'s `value`,
/// `std.scale`'s `mul` and `add`, `std.clamp`'s bounds, a table's elements,
/// a step's value, …): wide enough for every use in the repository (Hz,
/// ms, gains, frame counts up to 10⁵), well inside the engine's magnitude
/// bound ±10⁶ (`docs/semantics.md` §7). A larger value is built on the
/// signal path (a `std.scale`'s `in`, a signal input, with its `mul`); a
/// connection's scale into a parameter is clamped by the parameter's range
/// with the rest of its modulation.
pub(crate) const GENERIC: f64 = 100_000.0;

/// The interpolations of a buffer or a table.
pub(crate) const INTERP_VALUES: &[ValueLabel] = &[
    named(0.0, "none"),
    named(1.0, "linear"),
    named(2.0, "Hermite"),
];

/// An off/on gate parameter's values.
pub(crate) const OFF_ON: &[ValueLabel] = &[named(0.0, "off"), named(1.0, "on")];

/// The range `[−1, 1]` of a bipolar unit signal.
pub(crate) const BIPOLAR: Option<Range> = Some(Range {
    min: -1.0,
    max: 1.0,
});
