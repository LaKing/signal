//! `std.modal`.

use signal_core::{
    Combine, DirectPrimitive, Direction, Feedthrough, Inputs, ModuleDescriptor, Outputs,
    ParameterDescriptor, PortDescriptor, PortKind, PortShape, PrepareContext,
};

use crate::math::bounded;
use crate::sine_osc::FREQ_MAX;
use crate::svf::flush;
use crate::{at, parameter, port_at, round_half_up, signal_port};

mod ratios;
#[cfg(test)]
mod tests;

use ratios::{BAR_RATIOS, BELL_RATIOS, MEMBRANE_RATIOS, PLATE_RATIOS};

/// The most modes a bank has.
pub(crate) const MAX_MODES: usize = 64;

/// The explicit ratios.
const RATIOS: usize = 16;

const FREQ: f64 = 220.0;

/// The default `material`: bar.
const BAR: f64 = 1.0;

const MODES: f64 = 16.0;

const DECAY_S: f64 = 2.0;

const LAW: f64 = 1.0;

const POSITION: f64 = 0.3;

const PICKUP: f64 = 0.5;

/// The parameters before `ratio_1`.
const FIXED: usize = 6;

/// The index of `inharmonicity`, the first parameter after `ratio_16`; the
/// others follow in descriptor order.
const INHARMONICITY: usize = FIXED + RATIOS;

const DAMPING_TILT: usize = INHARMONICITY + 1;

const BRIGHTNESS: usize = INHARMONICITY + 2;

const PICKUP_AT: usize = INHARMONICITY + 3;

const PICKUP_MIX: usize = INHARMONICITY + 4;

const SPREAD: usize = INHARMONICITY + 5;

const GAIN: usize = INHARMONICITY + 6;

/// Every parameter.
const PARAMETERS: usize = GAIN + 1;

/// The largest pole radius, so `ρ < 1` for every setting: far enough below
/// 1 (about 450 ε) that the rounding of `ρ·cos θ`, `ρ·sin θ` and of the
/// recurrence (a few ε) cannot make a step grow `|z|`, and above every radius
/// of the bank before M2.10-8 (the largest is 1 − 6·10⁻¹³), so it changes
/// none of them.
const RHO_MAX: f64 = 1.0 - 1e-13;

/// The Nyquist fade: a mode is heard fully below `FADE_START·sr` and not at
/// all from `FADE_END·sr` (Nyquist) up, with a raised cosine between.
const FADE_START: f64 = 0.49;

const FADE_END: f64 = 0.5;

/// The non-finite guard's bounds: an infinite input sample, a recomputed
/// state component, and an output term.
const INPUT_LIMIT: f64 = 1e100;

const STATE_LIMIT: f64 = 1e150;

const TERM_LIMIT: f64 = 1e300;

/// The bounds of the mode-vector factors `1 + v`.
const FREQ_FACTOR: (f64, f64) = (0.0, 16.0);

const GAIN_FACTOR: (f64, f64) = (-16.0, 16.0);

const DECAY_FACTOR: (f64, f64) = (1.0 / 64.0, 64.0);

const fn ratio(name: &'static str, default: f64) -> ParameterDescriptor {
    parameter(
        name,
        PortKind::Generic,
        None,
        0.01,
        100.0,
        default,
        Combine::Add,
    )
}

const fn modes_port(name: &'static str) -> PortDescriptor {
    port_at(
        name,
        Direction::In,
        PortShape::Vector(MAX_MODES as u32),
        1,
        PortKind::Generic,
        None,
        None,
    )
}

const DESCRIPTOR: ModuleDescriptor = ModuleDescriptor {
    type_name: "std.modal",
    doc: "Modal resonator bank: up to 64 two-pole resonators at the mode ratios of a string, bar, plate, membrane or bell, or 16 explicit ratios, morphing continuously between neighbouring materials; T60 per mode decay_s·ratio^(−law), amplitudes from position, with inharmonicity, damping tilt, brightness, a pickup, seeded spread and per-mode vector inputs, all modulatable at audio rate.",
    ports: &[
        signal_port("in", Direction::In, PortKind::Audio, None, None),
        modes_port("mode_freq"),
        modes_port("mode_gain"),
        modes_port("mode_decay"),
        signal_port("out", Direction::Out, PortKind::Audio, None, None),
    ],
    parameters: &[
        parameter(
            "freq",
            PortKind::Frequency,
            Some("Hz"),
            0.0,
            FREQ_MAX,
            FREQ,
            Combine::Add,
        ),
        parameter(
            "material",
            PortKind::Generic,
            None,
            0.0,
            5.0,
            BAR,
            Combine::Add,
        ),
        parameter(
            "modes",
            PortKind::Generic,
            None,
            1.0,
            MAX_MODES as f64,
            MODES,
            Combine::Add,
        ),
        parameter(
            "decay_s",
            PortKind::Control,
            Some("s"),
            0.01,
            60.0,
            DECAY_S,
            Combine::Add,
        ),
        parameter("law", PortKind::Control, None, 0.0, 3.0, LAW, Combine::Add),
        parameter(
            "position",
            PortKind::Control,
            None,
            0.01,
            0.99,
            POSITION,
            Combine::Add,
        ),
        ratio("ratio_1", 1.0),
        ratio("ratio_2", 2.0),
        ratio("ratio_3", 3.0),
        ratio("ratio_4", 4.0),
        ratio("ratio_5", 5.0),
        ratio("ratio_6", 6.0),
        ratio("ratio_7", 7.0),
        ratio("ratio_8", 8.0),
        ratio("ratio_9", 9.0),
        ratio("ratio_10", 10.0),
        ratio("ratio_11", 11.0),
        ratio("ratio_12", 12.0),
        ratio("ratio_13", 13.0),
        ratio("ratio_14", 14.0),
        ratio("ratio_15", 15.0),
        ratio("ratio_16", 16.0),
        parameter(
            "inharmonicity",
            PortKind::Control,
            None,
            0.0,
            0.1,
            0.0,
            Combine::Add,
        ),
        parameter(
            "damping_tilt",
            PortKind::Control,
            None,
            0.0,
            10.0,
            0.0,
            Combine::Add,
        ),
        parameter(
            "brightness",
            PortKind::Control,
            None,
            -1.0,
            1.0,
            0.0,
            Combine::Add,
        ),
        parameter(
            "pickup",
            PortKind::Control,
            None,
            0.01,
            0.99,
            PICKUP,
            Combine::Add,
        ),
        parameter(
            "pickup_mix",
            PortKind::Control,
            None,
            0.0,
            1.0,
            0.0,
            Combine::Add,
        ),
        parameter(
            "spread",
            PortKind::Control,
            None,
            0.0,
            0.1,
            0.0,
            Combine::Add,
        ),
        parameter("gain", PortKind::Gain, None, 0.0, 4.0, 1.0, Combine::Add),
    ],
    feedthrough: Feedthrough::Direct,
    sink: None,
    source: None,
    latency: None,
    reproducibility: signal_core::Reproducibility::BitExact,
    category: Some(crate::category::PHYSICAL),
};

/// `std.modal`: a bank of up to 64 two-pole resonators, one per mode.
///
/// **Ports**
/// - `in` (signal in, audio, unbounded): the excitation, fed to every mode;
///   unconnected it reads 0.
/// - `mode_freq`, `mode_gain`, `mode_decay` (signal in, vector of 64,
///   generic): per-mode factors on the computed frequency, excitation gain
///   and T60. Row `k` (0-based) gives mode `k + 1` the factor `1 + v`,
///   clamped to `[0, 16]`, `[−16, 16]` and `[1/64, 64]`: an unconnected row
///   reads 0, so it multiplies by exactly 1; to multiply by `m`, send
///   `m − 1` (−1 mutes a mode's excitation, 1 doubles it). A NaN row reads
///   as 0.
/// - `out` (signal out, audio): the sum of the modes, within ±10⁶.
///
/// **Parameters** (all combine `add`, all read on every frame)
/// - `freq` (frequency, Hz, range `[1, sr/2]`, default 220): the frequency
///   of ratio 1. Declared `[0, 100 000]` (ADR 0043) as `std.osc`'s; `process`
///   limits it to at least 1 Hz, and a mode at or above `0.49·sr` gets no
///   excitation; a mode that rings there (moved up by a parameter while
///   ringing) fades out of the output by `h_k` and is silent from Nyquist
///   up, so it never aliases.
/// - `material` (generic, no unit, range `[0, 5]`, default 1): the mode
///   ratios `r_k`. At an integer: 0 string (`k`), 1 bar (free–free beam),
///   2 plate (simply supported square), 3 membrane (circular), 4 bell (12
///   partials of a minor-third bell, from the hum at ½), 5 explicit
///   (`ratio_1` … `ratio_16`); the tables are in the source, to 10
///   decimals. Between two integers `i < m < i + 1` (`t = m − i`) it morphs:
///   a mode both tables have rings at `r_i + t·(r_{i+1} − r_i)`; a mode only
///   one has keeps its ratio and is heard with the weight `1 − t` (only in
///   `i`) or `t` (only in `i + 1`), so a ringing mode fades out continuously
///   where its table ends (3–4: membrane 64 modes, bell 12; 4–5: bell 12,
///   explicit 16). The amplitude law is the same for every material.
/// - `modes` (generic, integer, range `[1, 64]`, default 16):
///   `round_half_up(modes)` modes sound, and no more than the material has
///   (between two materials, the larger of the two).
/// - `decay_s` (control, seconds, range `[0.01, 60]`, default 2): the T60
///   of ratio 1.
/// - `law` (control, no unit, range `[0, 3]`, default 1): the decay law,
///   `T60_k = decay_s·r_k^(−law)`; 0 decays every mode alike, 1 makes higher
///   modes decay as many periods as ratio 1.
/// - `position` (control, fraction, range `[0.01, 0.99]`, default 0.3):
///   where the bank is struck; mode `k` (1-based, in the table's order) is
///   excited with amplitude `sin(π·k·position)`.
/// - `ratio_1` … `ratio_16` (generic, no unit, range `[0.01, 100]`, defaults
///   1 … 16): the explicit ratios.
/// - `inharmonicity` (control, `B`, range `[0, 0.1]`, default 0): stiffness,
///   `f_k ×= √((1 + B·k²)/(1 + B))`, so mode 1 stays at `freq`
///   (`n·f·√(1 + B·n²)` normalised to the first mode).
/// - `damping_tilt` (control, `τ`, range `[0, 10]`, default 0): frequency
///   dependent damping beyond `law`, `T60_k /= 1 + τ·f_k/1000 Hz`.
/// - `brightness` (control, `b`, range `[−1, 1]`, default 0): the excitation
///   of mode `k` times `k^b`.
/// - `pickup` (control, fraction, range `[0.01, 0.99]`, default 0.5) and
///   `pickup_mix` (control, range `[0, 1]`, default 0): where the bank is
///   heard, separate from `position`. Mode `k` is heard with
///   `w_k = 1 − pickup_mix + pickup_mix·sin(π·k·pickup)`; at `pickup_mix` 0
///   every mode is heard alike.
/// - `spread` (control, range `[0, 0.1]`, default 0): mode `k`'s frequency
///   times `1 + spread·j_k`, with `j_k = 2u − 1` the instance's 64 first
///   `next_f64()` draws, taken in `prepare` (deterministic for a seed and an
///   address; `reset` keeps them).
/// - `gain` (gain, linear, range `[0, 4]`, default 1): on the sum.
///
/// **Feedthrough:** direct (`in[n]` reaches `out[n]`).
///
/// **Formula** (sr the sample rate; per mode k = 1 … K; φF, φG, φD the
/// mode-vector factors; m_k the morph weight):
///
/// ```text
/// f₁   = max(freq, 1)
/// f_k  = f₁·r_k·√((1 + B·k²)/(1 + B))·(1 + spread·j_k)·φF_k,   θ_k = 2π·f_k/sr
/// ρ_k  = min(10^(−3·r_k^law·(1 + τ·f_k/1000)/(decay_s·φD_k·sr)), 1 − 10⁻¹³)
/// a_k  = sin(π·k·position)·k^b                       0 when f_k ≥ 0.49·sr
/// g_k  = a_k·(2π·f₁/sr)·φG_k
/// h_k  = 1 (f_k < 0.49·sr), ½·(1 + cos(π·(f_k/sr − 0.49)/0.01)), 0 (f_k ≥ sr/2)
/// u_k[n] = ρ_k·(cos θ_k·u_k[n−1] − sin θ_k·v_k[n−1]) + g_k·cos θ_k·in[n]
/// v_k[n] = ρ_k·(sin θ_k·u_k[n−1] + cos θ_k·v_k[n−1]) + g_k·sin θ_k·in[n]
/// out[n] = clamp(gain·Σ_k w_k·m_k·h_k·v_k[n], ±10⁶)
/// ```
///
/// At an integer `material` and every added parameter and vector row at its
/// default, every added factor is exactly 1 and the operations are those of
/// the bank before M2.10-8, so its output is bit-identical.
///
/// Each mode is a two-pole resonator in coupled form: with
/// `z_k = u_k + j·v_k` it is `z_k[n] = e^(jθ_k)·(ρ_k·z_k[n−1] + g_k·in[n])`,
/// and the output is `Im z_k`.
/// Its poles are `ρ_k·e^(±jθ_k)`, as a direct-form
/// `y[n] = 2ρ·cos θ·y[n−1] − ρ²·y[n−2]` has, but its state is rotated and
/// scaled by `ρ_k < 1` on every frame, so `|z_k|` never grows by more than
/// the input adds, **whatever θ_k and ρ_k do from frame to frame**: with
/// ρ̄ and Ḡ the largest `ρ_k` and `|g_k|` so far and X the largest `|in|`,
/// `|z_k[n]| ≤ ρ̄·|z_k[n−1]| + Ḡ·X`, so `|z_k| ≤ Ḡ·X/(1 − ρ̄)` from rest
/// (a direct form does not: alternating its coefficients every frame can
/// grow without bound). Every coefficient may change on every frame and the
/// state is never reset by it: no change of a parameter makes the output
/// jump (the frequency and decay act on the state, the excitation gain on
/// new input, the pickup, morph weight and `gain` on the output, all per
/// frame), so modulation at audio rate has no zipper steps.
///
/// **Nyquist.** A mode is excited only below `0.49·sr`. One that rings
/// when a parameter (`freq`, `inharmonicity`, `spread`, `mode_freq`, a
/// ratio, the morph) moves it to `0.49·sr` or above keeps its state but is
/// heard with the weight `h_k`, a raised cosine from 1 at `0.49·sr` to 0 at
/// Nyquist, and not at all above: a sweep across Nyquist fades the mode out
/// instead of folding it back down as an alias. A mode at or above
/// `0.49·sr` with static parameters has never been excited and its state
/// is 0, so the fade changes no output of fixed parameters, and none of the
/// bank before M2.10-8 whose modes never moved past `0.49·sr` while
/// ringing.
///
/// **Bounds.** `ρ_k < 1` for every setting: the exponent is negative
/// (`r_k^law > 0`, `1 + τ·f_k/1000 ≥ 1`, `decay_s·φD_k > 0`), and the clamp
/// to `1 − 10⁻¹³` (well clear of the rounding of `ρ·cos θ`, `ρ·sin θ` and the
/// recurrence, a few ε) leaves every radius of the bank before M2.10-8 unchanged (the
/// largest, 1 − 6·10⁻¹³, is explicit ratio 0.01, law 3, decay_s 60 at
/// 192 kHz). Ḡ ≤ 64·16·2π·(2³² − 1)/2/sr (3.13·10⁸ at 44.1 kHz, `freq` at its
/// declared maximum and `mode_freq` −1 keeping the mode below the cutoff),
/// so for a unit input a mode can reach `Ḡ/(1 − ρ̄)` ≈ 7.7·10¹⁵ at every
/// rate (T60 = 60 s × 64, law 0) and the sum, before the clamp,
/// 4·64·7.7·10¹⁵ ≈ 2·10¹⁸: no range of the parameters keeps the output
/// within the fault limit (`docs/semantics.md` §7) for every input, so the
/// output is clamped to ±10⁶ instead, which changes no value the limit
/// accepts.
///
/// **Non-finite values** (an input sample from scaled sources can be any
/// finite value, ±∞ or NaN, and a parameter NaN): an infinite input sample
/// reads as ±10¹⁰⁰ and a NaN one as 0; a NaN `material` reads as 0 (string,
/// as `round_half_up(NaN) as i64` did); a NaN added parameter reads as its
/// default; a mode whose coefficients are not finite (a NaN `decay_s`,
/// `law`, `position` or ratio) is silent; a state component that would not
/// be finite is recomputed from the state clamped to ±10¹⁵⁰ and the input to
/// ±10¹⁰⁰, and clamped to ±10¹⁵⁰; a sum that would not be finite is taken
/// over the terms clamped to ±10³⁰⁰. Each acts only on a frame where the bank
/// before M2.10-8 produced a value that was not finite and reached its
/// output, on that frame or the next one the mode sounded, which the engine
/// faults: so the output is unchanged before such a fault, and the state and
/// output are always finite.
///
/// An impulse into mode k rings as
/// `a_k·(2π·f₁/sr)·ρ_k^n·sin((n + 1)·θ_k)`: a damped sinusoid at exactly
/// `f_k` with a T60 of `decay_s·r_k^(−law)` seconds. **The input is a force
/// density**: an excitation of area `J = Σ in[n]/sr` (unit·seconds), short
/// against the periods, rings every mode at amplitude `a_k·2π·f₁·J`, at any
/// sample rate. (Without the factor `2π·f₁/sr` the same excitation, which has
/// twice the frames at twice the rate, would ring twice as loud.) `pow`,
/// `sin`, `cos` and `sqrt` are `libm`'s. Starting state 0.
///
/// **Coefficients.** On a frame where a parameter differs (bitwise) from the
/// frame before, or a mode's vector rows do, the modes concerned are
/// visited: every sounding mode for a change of `freq`, `material`,
/// `decay_s`, `law`, `position` or an added parameter but `gain` (which acts
/// on the sum only and visits none); none for `modes`, which changes only
/// the count, but every mode that sounds again (it may have missed changes
/// while dormant); mode k alone for `ratio_k`, and only while the explicit
/// ratios sound; mode k alone for its vector rows. A visit compares the
/// mode's own inputs and recomputes `f_k` (a `sqrt`) only if `f₁`, `r_k`,
/// `inharmonicity`, `spread` or `φF_k` changed, the four coefficients only
/// if θ_k, ρ_k, `a_k`, the density or `φG_k` changed, and θ_k (`cos`, `sin`)
/// only if `f_k` changed, ρ_k only if `r_k`, `law`, `decay_s`, `φD_k`, `τ` or (while `τ ≠ 0`) `f_k`
/// did (one `pow`, and a second, `r_k^law`, only if `r_k` or `law` did),
/// `a_k` only if `position`, `brightness` or the cutoff did (a `sin`, and a
/// `pow`, `k^b`, only if `brightness` did), and the output weight only if
/// `pickup`, `pickup_mix`, `m_k` or `h_k` did (`h_k`, a `cos` inside the
/// fade band, with θ_k). A mode's state is kept when its coefficients
/// change. A mode outside the sounding `K` (fewer `modes`, or a morph) is
/// neither advanced nor heard: its state stays frozen where it stopped,
/// without decaying, and when the mode returns it resumes from there (the
/// morph weight brings it back from 0, so the output stays continuous).
/// Each state is flushed to exactly 0 below 1e-9
/// (`docs/dsp-conventions.md`, "Denormals").
/// Work per frame is proportional to the sounding modes, at most 64, plus a
/// bounded recomputation for the modes visited.
#[derive(Clone, Debug)]
pub struct Modal {
    sample_rate: f64,
    /// The parameters of the last frame, as read (`None`: none yet).
    params: Option<[f64; PARAMETERS]>,
    /// From the parameters: the modes that sound, `2π·f₁/sr`, and the
    /// material as the table below and the step `t` towards the next one.
    count: usize,
    density: f64,
    table: usize,
    step: f64,
    /// `j_k`, drawn in `prepare`.
    jitter: [f64; MAX_MODES],
    modes: [Mode; MAX_MODES],
    /// `(u_k, v_k)` of the last frame.
    state: [(f64, f64); MAX_MODES],
    /// Test-only: how often the guard acted and how many frames recomputed
    /// a transcendental function, and a switch that visits every mode from
    /// scratch on every frame (the oracle the cache is checked against).
    #[cfg(test)]
    guards: usize,
    #[cfg(test)]
    recomputes: usize,
    #[cfg(test)]
    visits: usize,
    #[cfg(test)]
    rebuilds: usize,
    #[cfg(test)]
    force: bool,
}

/// One mode's coefficients and what they were computed from.
#[derive(Clone, Copy, Debug, Default)]
struct Mode {
    /// `ρ·cos θ`, `ρ·sin θ`, `g·cos θ`, `g·sin θ`.
    rc: f64,
    rs: f64,
    gc: f64,
    gs: f64,
    /// The output weight `w_k·m_k`.
    weight: f64,
    /// Whether the fields below describe the coefficients (false after
    /// `reset`).
    valid: bool,
    /// The vector rows' factors `(φF, φG, φD)` of the last visit.
    factors: [f64; 3],
    /// `f_k`, and its `cos θ`, `sin θ` and Nyquist fade `h_k`.
    f: f64,
    cos: f64,
    sin: f64,
    fade: f64,
    /// `(f₁, r_k, B, spread, φF)` of `f_k`.
    f_key: [f64; 5],
    /// `(density, φG)` of `gc`, `gs`.
    g_key: [f64; 2],
    /// `(r_k, law)`, and `r_k^law`.
    power_key: [f64; 2],
    power: f64,
    /// `(r_k, law, decay_s, φD, τ, f_k or 0)`, and `ρ_k`.
    rho_key: [f64; 6],
    rho: f64,
    /// `brightness`, and `k^b`.
    bright_key: f64,
    bright: f64,
    /// `(position, brightness, cutoff)`, and `a_k`.
    amplitude_key: [f64; 3],
    amplitude: f64,
    /// `(pickup, pickup_mix, m_k, h_k)` of the weight.
    weight_key: [f64; 4],
}

impl Default for Modal {
    fn default() -> Self {
        Modal {
            sample_rate: 0.0,
            params: None,
            count: 0,
            density: 0.0,
            table: 0,
            step: 0.0,
            jitter: [0.0; MAX_MODES],
            modes: [Mode::default(); MAX_MODES],
            state: [(0.0, 0.0); MAX_MODES],
            #[cfg(test)]
            guards: 0,
            #[cfg(test)]
            recomputes: 0,
            #[cfg(test)]
            visits: 0,
            #[cfg(test)]
            rebuilds: 0,
            #[cfg(test)]
            force: false,
        }
    }
}

/// The ratio of mode `k` (0-based) of table `table` (0 string … 5 explicit),
/// with the explicit ratios `explicit`; `None` past the table's last mode.
fn table_ratio(table: usize, k: usize, explicit: &[f64]) -> Option<f64> {
    match table {
        0 => (k < MAX_MODES).then_some(k as f64 + 1.0),
        1 => BAR_RATIOS.get(k).copied(),
        2 => PLATE_RATIOS.get(k).copied(),
        3 => MEMBRANE_RATIOS.get(k).copied(),
        4 => BELL_RATIOS.get(k).copied(),
        _ => explicit.get(k).copied(),
    }
}

/// The modes of table `table`.
fn table_len(table: usize) -> usize {
    match table {
        0..=3 => MAX_MODES,
        4 => BELL_RATIOS.len(),
        _ => RATIOS,
    }
}

/// The ratio of mode `k` (0-based) of the integer `material`, with the
/// explicit ratios `explicit`; `None` past the material's last mode.
pub(crate) fn mode_ratio(material: f64, k: usize, explicit: &[f64]) -> Option<f64> {
    table_ratio(
        round_half_up(material).clamp(0.0, 5.0) as usize,
        k,
        explicit,
    )
}

/// The Nyquist fade `h(f)` of a mode at `f` Hz, at `sample_rate`: 1 below
/// `0.49·sr` (exactly), 0 from `0.5·sr` up (exactly), and
/// `½·(1 + cos(π·(f/sr − 0.49)/0.01))` between, so it falls smoothly (with a
/// continuous slope) as the mode approaches Nyquist. A NaN `f` gives NaN.
pub(crate) fn nyquist_fade(f: f64, sample_rate: f64) -> f64 {
    if f < FADE_START * sample_rate {
        1.0
    } else if f >= FADE_END * sample_rate {
        0.0
    } else {
        let x = (f / sample_rate - FADE_START) / (FADE_END - FADE_START);
        0.5 * (1.0 + libm::cos(std::f64::consts::PI * x))
    }
}

/// Whether two keys are the same bits (a NaN equals itself).
fn same<const N: usize>(a: &[f64; N], b: &[f64; N]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

/// The factor `1 + v` of vector row `k` on frame `n` of a call of `frames`,
/// clamped to `(lo, hi)`; a missing row reads 0, as does a NaN.
fn factor(rows: &[f64], k: usize, frames: usize, n: usize, (lo, hi): (f64, f64)) -> f64 {
    let v = rows.get(k * frames + n).copied().unwrap_or(0.0);
    let v = if v.is_nan() { 0.0 } else { v };
    (1.0 + v).clamp(lo, hi)
}

/// The value of a guarded input sample: ±∞ reads as ±[`INPUT_LIMIT`], NaN
/// as 0.
fn finite_input(x: f64) -> f64 {
    match x {
        x if x.is_finite() => x,
        x if x.is_nan() => 0.0,
        x => INPUT_LIMIT.copysign(x),
    }
}

impl Modal {
    /// The parameters of frame `n`, with a NaN `material` read as 0 and a
    /// NaN added parameter as its default.
    fn read(lanes: &[&[f64]; PARAMETERS], n: usize) -> [f64; PARAMETERS] {
        let defaults = DESCRIPTOR.parameters;
        std::array::from_fn(|i| {
            let default = defaults.get(i).map_or(0.0, |d| d.default);
            let value = at(lanes.get(i).copied().unwrap_or(&[]), n, default);
            match i {
                1 if value.is_nan() => 0.0,
                1 => value.clamp(0.0, 5.0),
                i if i >= INHARMONICITY && value.is_nan() => default,
                _ => value,
            }
        })
    }

    /// What follows from the parameters alone: the sounding modes, the
    /// density factor and the material's tables.
    fn globals(&mut self, p: &[f64; PARAMETERS]) {
        let freq = p[0].max(1.0);
        self.density = std::f64::consts::TAU * freq / self.sample_rate;
        let wanted = (round_half_up(p[2]).max(1.0) as usize).min(MAX_MODES);
        let lower = libm::floor(p[1]);
        self.table = lower as usize;
        self.step = p[1] - lower;
        let available = match self.step == 0.0 {
            true => table_len(self.table),
            false => table_len(self.table).max(table_len(self.table + 1)),
        };
        self.count = wanted.min(available);
    }

    /// The ratio `r_k` and morph weight `m_k` of mode `k` (0-based).
    fn ratio(&self, p: &[f64; PARAMETERS], k: usize) -> (f64, f64) {
        let explicit = p.get(FIXED..FIXED + RATIOS).unwrap_or(&[]);
        let t = self.step;
        if t == 0.0 {
            return (mode_ratio(p[1], k, explicit).unwrap_or(1.0), 1.0);
        }
        let a = table_ratio(self.table, k, explicit);
        let b = table_ratio(self.table + 1, k, explicit);
        match (a, b) {
            (Some(a), Some(b)) => (a + t * (b - a), 1.0),
            (Some(a), None) => (a, 1.0 - t),
            (None, Some(b)) => (b, t),
            (None, None) => (1.0, 0.0),
        }
    }

    /// Recomputes what changed of mode `k`'s coefficients, given the
    /// parameters `p` and its vector rows' factors; true if a transcendental
    /// function was evaluated.
    fn visit(&mut self, p: &[f64; PARAMETERS], k: usize, factors: [f64; 3]) -> bool {
        use std::f64::consts::{PI, TAU};
        #[cfg(test)]
        {
            self.visits += 1;
        }
        let (r, m) = self.ratio(p, k);
        let [freq_factor, gain_factor, decay_factor] = factors;
        let kk = k as f64 + 1.0;
        let jitter = self.jitter.get(k).copied().unwrap_or(0.0);
        let sr = self.sample_rate;
        let density = self.density;
        let Some(mode) = self.modes.get_mut(k) else {
            return false;
        };
        let fresh = !mode.valid;
        let mut recomputed = false;
        // f_k from (f₁, r_k, B, spread, φF): the root only when they moved.
        let f_key = [p[0].max(1.0), r, p[INHARMONICITY], p[SPREAD], freq_factor];
        let f = if !fresh && same(&f_key, &mode.f_key) {
            mode.f
        } else {
            let [freq, r, b, spread, freq_factor] = f_key;
            // At B = 0 the factor is √(1/1) = 1 exactly; skip the root.
            let stiffness = match b == 0.0 {
                true => 1.0,
                false => libm::sqrt((1.0 + b * kk * kk) / (1.0 + b)),
            };
            mode.f_key = f_key;
            freq * r * stiffness * (1.0 + spread * jitter) * freq_factor
        };
        let theta_moved = fresh || f.to_bits() != mode.f.to_bits();
        if theta_moved {
            let theta = TAU * f / sr;
            (mode.f, mode.cos, mode.sin) = (f, libm::cos(theta), libm::sin(theta));
            mode.fade = nyquist_fade(f, sr);
            recomputed = true;
        }
        let mut moved = theta_moved;
        let tau = p[DAMPING_TILT];
        let rho_key = [
            r,
            p[4],
            p[3],
            decay_factor,
            tau,
            if tau == 0.0 { 0.0 } else { f },
        ];
        if fresh || !same(&rho_key, &mode.rho_key) {
            let [r, law, decay_s, ..] = rho_key;
            // `r_k^law` only when r_k or law moved (not for decay_s, φD, τ).
            if fresh || !same(&[r, law], &mode.power_key) {
                mode.power = libm::pow(r, law);
                mode.power_key = [r, law];
            }
            let tilt = if tau == 0.0 {
                1.0
            } else {
                1.0 + tau * f / 1000.0
            };
            let rho = libm::pow(
                10.0,
                -3.0 * mode.power * tilt / (decay_s * decay_factor * sr),
            );
            // Not `min`, which would turn a NaN into a radius.
            mode.rho = if rho > RHO_MAX { RHO_MAX } else { rho };
            mode.rho_key = rho_key;
            recomputed = true;
            moved = true;
        }
        let cutoff = if f < 0.49 * sr { 1.0 } else { 0.0 };
        let amplitude_key = [p[5], p[BRIGHTNESS], cutoff];
        if fresh || !same(&amplitude_key, &mode.amplitude_key) {
            let [position, brightness, _] = amplitude_key;
            // `k^b` only when brightness moved (not for position).
            if fresh || brightness.to_bits() != mode.bright_key.to_bits() {
                mode.bright = libm::pow(kk, brightness);
                mode.bright_key = brightness;
            }
            mode.amplitude = if cutoff == 1.0 {
                libm::sin(PI * kk * position) * mode.bright
            } else {
                0.0
            };
            mode.amplitude_key = amplitude_key;
            recomputed = true;
            moved = true;
        }
        let weight_key = [p[PICKUP_AT], p[PICKUP_MIX], m, mode.fade];
        if fresh || !same(&weight_key, &mode.weight_key) {
            let [pickup, mix, m, fade] = weight_key;
            let heard = if mix == 0.0 {
                0.0
            } else {
                libm::sin(PI * kk * pickup)
            };
            let weight = (1.0 - mix + mix * heard) * m * fade;
            mode.weight = if weight.is_finite() { weight } else { 0.0 };
            mode.weight_key = weight_key;
            recomputed = true;
        }
        // The four coefficients only when θ, ρ, a_k, the density or φG moved
        // (the weight is applied on the output and needs none of them).
        let g_key = [density, gain_factor];
        let rebuilt = moved || !same(&g_key, &mode.g_key);
        if rebuilt {
            let g = mode.amplitude * density * gain_factor;
            let (rho, cos, sin) = (mode.rho, mode.cos, mode.sin);
            let (rc, rs, gc, gs) = (rho * cos, rho * sin, g * cos, g * sin);
            (mode.rc, mode.rs, mode.gc, mode.gs) =
                if rc.is_finite() && rs.is_finite() && gc.is_finite() && gs.is_finite() {
                    (rc, rs, gc, gs)
                } else {
                    (0.0, 0.0, 0.0, 0.0)
                };
            mode.g_key = g_key;
        }
        mode.factors = factors;
        mode.valid = true;
        #[cfg(test)]
        {
            self.rebuilds += usize::from(rebuilt);
        }
        recomputed
    }
}

impl DirectPrimitive for Modal {
    fn describe() -> ModuleDescriptor {
        DESCRIPTOR
    }

    fn prepare(&mut self, ctx: &PrepareContext) {
        self.sample_rate = ctx.sample_rate;
        let mut stream = ctx.rng.clone();
        for j in &mut self.jitter {
            *j = 2.0 * stream.next_f64() - 1.0;
        }
        self.reset();
    }

    fn reset(&mut self) {
        self.params = None;
        self.count = 0;
        for mode in &mut self.modes {
            mode.valid = false;
        }
        self.state = [(0.0, 0.0); MAX_MODES];
    }

    fn process(&mut self, inputs: &Inputs<'_>, outputs: &mut Outputs<'_>) {
        let x = inputs.signal(0);
        let frames = inputs.frames();
        let lanes: [&[f64]; PARAMETERS] = std::array::from_fn(|i| inputs.parameter(i));
        let freq_rows = inputs.rows(1, MAX_MODES);
        let gain_rows = inputs.rows(1 + MAX_MODES, MAX_MODES);
        let decay_rows = inputs.rows(1 + 2 * MAX_MODES, MAX_MODES);
        for (n, out) in outputs.signal(0).iter_mut().enumerate() {
            let p = Self::read(&lanes, n);
            // What changed: `gain` acts on the sum only, `modes` on the count
            // only, `ratio_k` on mode k only (and only while the explicit
            // ratios sound), every other parameter on every mode.
            let (global, count_changed, ratios) = match &self.params {
                None => (true, true, 0u32),
                Some(q) => q.iter().zip(&p).enumerate().fold(
                    (false, false, 0u32),
                    |(global, count, ratios), (i, (a, b))| match a.to_bits() == b.to_bits() {
                        true => (global, count, ratios),
                        false if i == GAIN => (global, count, ratios),
                        false if i == 2 => (global, true, ratios),
                        false if (FIXED..FIXED + RATIOS).contains(&i) => {
                            (global, count, ratios | 1 << (i - FIXED))
                        }
                        false => (true, count, ratios),
                    },
                ),
            };
            self.params = Some(p);
            let before = self.count;
            if global || count_changed {
                self.globals(&p);
            }
            let explicit = match self.step == 0.0 {
                true => self.table == 5,
                false => self.table == 4,
            };
            let ratios = if explicit { ratios } else { 0 };
            #[cfg(test)]
            let force = self.force;
            #[cfg(not(test))]
            let force = false;
            let mut recomputed = false;
            for k in 0..self.count {
                let factors = [
                    factor(freq_rows, k, frames, n, FREQ_FACTOR),
                    factor(gain_rows, k, frames, n, GAIN_FACTOR),
                    factor(decay_rows, k, frames, n, DECAY_FACTOR),
                ];
                let Some(mode) = self.modes.get_mut(k) else {
                    break;
                };
                if force {
                    mode.valid = false;
                }
                let ratio_changed = k < RATIOS && ratios >> k & 1 == 1;
                // A mode that sounds again may have missed changes while it
                // was dormant; its visit compares them and recomputes only
                // what they touched.
                let returning = k >= before;
                if global
                    || ratio_changed
                    || returning
                    || !mode.valid
                    || !same(&factors, &mode.factors)
                {
                    recomputed |= self.visit(&p, k, factors);
                }
            }
            #[cfg(test)]
            {
                self.recomputes += usize::from(recomputed);
            }
            let _ = recomputed;
            let input = finite_input(at(x, n, 0.0));
            let mut sum = 0.0;
            let modes = self.modes.iter().zip(self.state.iter_mut());
            for (m, (u, v)) in modes.take(self.count) {
                let mut next_u = flush(m.rc * *u - m.rs * *v + m.gc * input);
                let mut next_v = flush(m.rs * *u + m.rc * *v + m.gs * input);
                if !(next_u.is_finite() && next_v.is_finite()) {
                    let (lu, lv) = (
                        u.clamp(-STATE_LIMIT, STATE_LIMIT),
                        v.clamp(-STATE_LIMIT, STATE_LIMIT),
                    );
                    let li = input.clamp(-INPUT_LIMIT, INPUT_LIMIT);
                    if !next_u.is_finite() {
                        next_u =
                            (m.rc * lu - m.rs * lv + m.gc * li).clamp(-STATE_LIMIT, STATE_LIMIT);
                    }
                    if !next_v.is_finite() {
                        next_v =
                            (m.rs * lu + m.rc * lv + m.gs * li).clamp(-STATE_LIMIT, STATE_LIMIT);
                    }
                    #[cfg(test)]
                    {
                        self.guards += 1;
                    }
                }
                *u = next_u;
                *v = next_v;
                sum += m.weight * *v;
            }
            let gain = p[GAIN];
            let mut y = gain * sum;
            if !y.is_finite() {
                let terms = self.modes.iter().zip(self.state.iter()).take(self.count);
                let sum: f64 = terms
                    .map(|(m, (_, v))| (m.weight * v).clamp(-TERM_LIMIT, TERM_LIMIT))
                    .sum();
                y = gain * sum;
                #[cfg(test)]
                {
                    self.guards += 1;
                }
            }
            let y = bounded(y);
            *out = if y.is_nan() { 0.0 } else { y };
        }
    }
}
