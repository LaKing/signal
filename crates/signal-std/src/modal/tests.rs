use super::{
    BRIGHTNESS, DAMPING_TILT, DECAY_S, DESCRIPTOR, FIXED, GAIN, INHARMONICITY, MAX_MODES, Modal,
    PARAMETERS, PICKUP_AT, PICKUP_MIX, POSITION, RATIOS, SPREAD, mode_ratio,
};
use signal_core::DirectPrimitive;
use signal_core::{Inputs, Outputs};

use crate::string::measure::partial;
use crate::testing::{Timeline, context, render, stream};
use signal_core::RngStream;

mod faults;
mod legacy;
mod modulation;

/// The vector rows: `mode_freq`, `mode_gain`, `mode_decay`.
const ROWS: usize = 3 * MAX_MODES;

/// The bank's response to a unit impulse on frame 0.
fn impulse(params: &[(usize, f64)], sample_rate: f64, frames: usize) -> Vec<f64> {
    let mut modal = bank(sample_rate);
    let mut x = vec![0.0; frames];
    x[0] = 1.0;
    run(&mut modal, &lanes(frames, params), &x, &[], 256)
}

/// A bank prepared at `sample_rate` (seed 0).
fn bank(sample_rate: f64) -> Modal {
    let mut modal = Modal::default();
    modal.prepare(&context(sample_rate, 256, 0));
    modal
}

/// Every parameter's lane at its default, with `set` held.
fn lanes(frames: usize, set: &[(usize, f64)]) -> Vec<Vec<f64>> {
    let mut lanes: Vec<Vec<f64>> = DESCRIPTOR
        .parameters
        .iter()
        .map(|p| vec![p.default; frames])
        .collect();
    for &(i, value) in set {
        lanes[i] = vec![value; frames];
    }
    lanes
}

/// Renders `x` through `modal` with `lanes` and the vector `rows` (all
/// 192, or none), in calls of `block`.
fn run(
    modal: &mut Modal,
    lanes: &[Vec<f64>],
    x: &[f64],
    rows: &[Vec<f64>],
    block: usize,
) -> Vec<f64> {
    let mut signals: Vec<&[f64]> = vec![x];
    signals.extend(rows.iter().map(Vec::as_slice));
    let parameters: Vec<&[f64]> = lanes.iter().map(Vec::as_slice).collect();
    let timeline = Timeline {
        signals: &signals,
        parameters: &parameters,
        triggers: &[],
    };
    render(modal, &timeline, x.len(), block).signals[0].clone()
}

/// One frame: input `x`, parameters `p`, vector rows `rows` (empty: none).
fn step(modal: &mut Modal, p: &[f64], x: f64, rows: &[f64]) -> f64 {
    let mut signals = vec![x];
    signals.extend_from_slice(rows);
    let mut out = [f64::NAN];
    modal.process(
        &Inputs::new(1, &signals, p, &[], &[]),
        &mut Outputs::new(1, &mut out, &mut []),
    );
    out[0]
}

fn defaults() -> Vec<f64> {
    DESCRIPTOR.parameters.iter().map(|p| p.default).collect()
}

/// Sets the coefficients for the parameters `p`, every mode visited.
fn coefficients(modal: &mut Modal, p: &[f64; PARAMETERS]) {
    modal.params = Some(*p);
    modal.globals(p);
    for k in 0..modal.count {
        modal.visit(p, k, [1.0; 3]);
    }
}

fn uniform(s: &mut RngStream, lo: f64, hi: f64) -> f64 {
    lo + (hi - lo) * s.next_f64()
}

/// AC2: for every material, each mode's frequency is within 0.1 % of
/// `freq·r_k` and its T60 within 1 % of `decay_s·r_k^(−law)`, at two laws.
#[test]
fn modes_ring_at_their_ratios_and_decay_by_the_law() {
    let (sample_rate, freq, decay_s) = (48_000.0, 110.0, 3.0);
    let explicit = [1.0, 1.37, 2.71, 4.05, 5.92, 7.3, 9.1, 11.55];
    for material in 0..=5 {
        for law in [1.0, 0.5] {
            let mut params = vec![(0, freq), (1, material as f64), (2, 8.0)];
            params.extend([(3, decay_s), (4, law), (5, 0.37)]);
            params.extend(explicit.iter().enumerate().map(|(i, &r)| (FIXED + i, r)));
            let y = impulse(&params, sample_rate, 2 * 48_000);
            for k in 0..8 {
                let r = mode_ratio(material as f64, k, &explicit).unwrap();
                // Neighbours closer than 3 % are not resolved by the
                // windows below; none are among the first 8 modes.
                let f = freq * r;
                let t60 = decay_s * libm::pow(r, -law);
                // Windows a third of the T60 apart: a 20 dB fall.
                let span = ((t60 / 3.0).min(0.5) * sample_rate) as usize;
                let (measured, measured_t60) = partial(&y, f, 0, span, span, sample_rate);
                println!(
                    "material {material}, law {law}, mode {}: {measured:.4} Hz \
                         (expected {f:.4}), T60 {measured_t60:.4} s (expected {t60:.4})",
                    k + 1
                );
                assert!((measured / f - 1.0).abs() < 1e-3, "frequency");
                assert!((measured_t60 / t60 - 1.0).abs() < 0.01, "T60");
            }
        }
    }
}

/// The amplitudes follow the position: struck in the middle, a string's
/// even modes are silent; mode 1's impulse response is exactly
/// `a₁·θ₁·ρ^n·sin((n + 1)θ₁)`.
#[test]
fn amplitudes_follow_the_position() {
    let sample_rate = 48_000.0;
    let y = impulse(
        &[(0, 300.0), (1, 0.0), (2, 2.0), (5, 0.5)],
        sample_rate,
        4800,
    );
    let theta = std::f64::consts::TAU * 300.0 / sample_rate;
    let rho = libm::pow(10.0, -3.0 / (DECAY_S * sample_rate));
    for (n, &v) in y.iter().enumerate().take(1000) {
        let expected = theta * libm::pow(rho, n as f64) * libm::sin((n as f64 + 1.0) * theta);
        approx::assert_abs_diff_eq!(v, expected, epsilon = 1e-12);
    }
}

/// The input is a force density: the same 1 ms raised-cosine strike rings
/// every mode alike at 44.1, 48, 96 and 192 kHz (to the sampling of the
/// pulse), at `a_k·2π·f₁·J`.
#[test]
fn a_strike_rings_alike_at_every_rate() {
    let (freq, position) = (200.0, 0.37);
    for sample_rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        let mut modal = bank(sample_rate);
        let frames = sample_rate as usize;
        let lanes = lanes(
            frames,
            &[(0, freq), (1, 0.0), (2, 3.0), (3, 2.0), (5, position)],
        );
        let width = 0.001 * sample_rate;
        let x: Vec<f64> = (0..frames)
            .map(|n| match (n as f64) < width {
                true => 0.5 - 0.5 * libm::cos(std::f64::consts::TAU * n as f64 / width),
                false => 0.0,
            })
            .collect();
        let area: f64 = x.iter().sum::<f64>() / sample_rate;
        let y = run(&mut modal, &lanes, &x, &[], 256);
        let span = frames / 4;
        for k in 1..=3 {
            let f = freq * k as f64;
            // The windowed DFT of a damped sinusoid of amplitude A starting
            // at t = 0, measured on [span, 2·span): A/4·e^(−σ·t)·span
            // (Hann gain ½, one side ½), σ from the T60.
            let (magnitude, _) = crate::string::measure::component(&y, span, span, f, sample_rate);
            let t60 = DECAY_S / k as f64;
            let sigma = 3.0 * std::f64::consts::LN_10 / t60;
            let window: f64 = (0..span)
                .map(|i| {
                    let w = 0.5 - 0.5 * libm::cos(std::f64::consts::TAU * i as f64 / span as f64);
                    w * libm::exp(-sigma * (span + i) as f64 / sample_rate)
                })
                .sum();
            let amplitude = 2.0 * magnitude / window;
            let a_k = libm::sin(std::f64::consts::PI * k as f64 * position);
            // A 1 ms pulse is short against 1.7 ms (600 Hz): its spectrum
            // at f_k, |X(f_k)|/J, is the raised cosine's, below 1.
            let shape = {
                let u = f * 0.001;
                (libm::sin(std::f64::consts::PI * u) / (std::f64::consts::PI * u)) / (1.0 - u * u)
            };
            let expected = (a_k * std::f64::consts::TAU * freq * area * shape).abs();
            println!(
                "{sample_rate} Hz, mode {k}: amplitude {amplitude:.6} (expected {expected:.6})"
            );
            assert!((amplitude / expected - 1.0).abs() < 0.01);
        }
    }
}

/// Modes at or above 0.49·sr get no excitation, and a material has no
/// more modes than its table.
#[test]
fn modes_stop_below_nyquist_and_at_the_table() {
    let mut modal = bank(48_000.0);
    let mut p = [0.0; PARAMETERS];
    p.copy_from_slice(&defaults());
    p[0] = 1000.0;
    p[2] = 64.0;
    coefficients(&mut modal, &p);
    assert_eq!(modal.count, 64);
    // Bar mode 6 is 18.6 kHz, mode 7 is 24.8 kHz ≥ 23.52 kHz.
    assert!(modal.modes[5].gs != 0.0);
    assert!(modal.modes[6..].iter().all(|m| m.gc == 0.0 && m.gs == 0.0));
    p[1] = 4.0;
    coefficients(&mut modal, &p);
    assert_eq!(modal.count, 12);
    p[1] = 5.0;
    coefficients(&mut modal, &p);
    assert_eq!(modal.count, 16);
    // Between the bell and the explicit ratios, the larger table.
    p[1] = 4.5;
    coefficients(&mut modal, &p);
    assert_eq!(modal.count, 16);
    p[1] = 3.5;
    coefficients(&mut modal, &p);
    assert_eq!(modal.count, 64);
}

/// T-M2 (AC3, AC10): with `inharmonicity` B, mode k of a string rings
/// within 0.1 % of `freq·k·√((1 + B·k²)/(1 + B))` (mode 1 at `freq`), and
/// its T60 is still `decay_s·k^(−law)`; with `damping_tilt` τ the T60 is
/// `decay_s·k^(−law)/(1 + τ·f_k/1000)` within 1 %; with `spread` s, mode
/// k rings at `freq·k·(1 + s·j_k)`, `j_k` replayed from the instance's
/// stream.
#[test]
fn inharmonicity_damping_tilt_and_spread_follow_their_formulas() {
    let (sample_rate, freq, decay_s, law) = (48_000.0, 110.0, 3.0, 0.5);
    let mut draws = stream(0);
    let jitter: Vec<f64> = (0..MAX_MODES)
        .map(|_| 2.0 * draws.next_f64() - 1.0)
        .collect();
    let cases: [(f64, f64, f64); 4] = [
        (1e-3, 0.0, 0.0),
        (1e-2, 0.0, 0.0),
        (0.0, 2.0, 0.0),
        (0.0, 0.0, 0.05),
    ];
    for (b, tau, spread) in cases {
        let params = [
            (0, freq),
            (1, 0.0),
            (2, 8.0),
            (3, decay_s),
            (4, law),
            (5, 0.37),
            (INHARMONICITY, b),
            (DAMPING_TILT, tau),
            (SPREAD, spread),
        ];
        let y = impulse(&params, sample_rate, 2 * 48_000);
        for k in 1..=8 {
            let kk = k as f64;
            let f = freq
                * kk
                * libm::sqrt((1.0 + b * kk * kk) / (1.0 + b))
                * (1.0 + spread * jitter[k - 1]);
            let t60 = decay_s * libm::pow(kk, -law) / (1.0 + tau * f / 1000.0);
            let span = ((t60 / 3.0).min(0.5) * sample_rate) as usize;
            let (measured, measured_t60) = partial(&y, f, 0, span, span, sample_rate);
            println!(
                "B {b}, τ {tau}, spread {spread}, mode {k}: {measured:.4} Hz (expected \
                     {f:.4}), T60 {measured_t60:.4} s (expected {t60:.4})"
            );
            assert!((measured / f - 1.0).abs() < 1e-3, "frequency");
            assert!((measured_t60 / t60 - 1.0).abs() < 0.01, "T60");
        }
    }
}

/// T-M2 (AC3, AC4): `gain`, the pickup and the mode vectors act exactly:
/// `gain` scales the output; at `pickup_mix` 1 a single mode is heard at
/// `sin(π·pickup)`; `brightness` multiplies mode k's excitation by
/// `k^b`; a `mode_gain` row of 0 leaves the bank unchanged, 1 doubles the
/// mode and −1 mutes it; `mode_freq` 1 doubles the frequency and
/// `mode_decay` 1 the T60.
#[test]
fn gain_pickup_brightness_and_mode_vectors_act_exactly() {
    let (sample_rate, frames) = (48_000.0, 48_000);
    let base = [(0, 300.0), (1, 0.0), (2, 1.0), (5, 0.5)];
    let mut x = vec![0.0; frames];
    x[0] = 1.0;
    let render_with = |set: &[(usize, f64)], row: Option<(usize, f64)>| {
        let mut all = base.to_vec();
        all.extend_from_slice(set);
        let mut modal = bank(sample_rate);
        let rows = match row {
            Some((r, v)) => {
                let mut rows = vec![vec![0.0; frames]; ROWS];
                rows[r] = vec![v; frames];
                rows
            }
            None => Vec::new(),
        };
        run(&mut modal, &lanes(frames, &all), &x, &rows, 64)
    };
    let plain = render_with(&[], None);
    let scaled = render_with(&[(GAIN, 2.5)], None);
    assert!(
        plain
            .iter()
            .zip(&scaled)
            .all(|(a, b)| b.to_bits() == (2.5 * a).to_bits())
    );
    let heard = render_with(&[(PICKUP_MIX, 1.0), (PICKUP_AT, 0.3)], None);
    let w = libm::sin(std::f64::consts::PI * 0.3);
    assert!(
        plain
            .iter()
            .zip(&heard)
            .all(|(a, b)| b.to_bits() == (w * a).to_bits())
    );
    assert_eq!(render_with(&[], Some((MAX_MODES, 0.0))), plain);
    let doubled = render_with(&[], Some((MAX_MODES, 1.0)));
    assert!(
        plain
            .iter()
            .zip(&doubled)
            .all(|(a, b)| b.to_bits() == (2.0 * a).to_bits())
    );
    assert!(
        render_with(&[], Some((MAX_MODES, -1.0)))
            .iter()
            .all(|&y| y == 0.0)
    );
    let span = 12_000;
    let octave = render_with(&[], Some((0, 1.0)));
    let (f, _) = partial(&octave, 600.0, 0, span, span, sample_rate);
    assert!((f / 600.0 - 1.0).abs() < 1e-3, "mode_freq: {f}");
    let longer = render_with(&[], Some((2 * MAX_MODES, 1.0)));
    let (_, t60) = partial(&longer, 300.0, 0, span, span, sample_rate);
    assert!(
        (t60 / (2.0 * DECAY_S) - 1.0).abs() < 0.01,
        "mode_decay: {t60}"
    );
    // brightness b: mode k's amplitude is sin(π·k·position)·k^b.
    let mut modal = bank(sample_rate);
    let mut p = [0.0; PARAMETERS];
    p.copy_from_slice(&defaults());
    p[BRIGHTNESS] = 0.7;
    coefficients(&mut modal, &p);
    for k in 0..modal.count {
        let kk = k as f64 + 1.0;
        let expected = match modal.modes[k].f < 0.49 * sample_rate {
            true => libm::sin(std::f64::consts::PI * kk * POSITION) * libm::pow(kk, 0.7),
            false => 0.0,
        };
        assert_eq!(modal.modes[k].amplitude, expected);
    }
}

/// T-M3 (AC2, AC10): the morph is continuous. Sweeping `material` from 0
/// to 5 in steps of 10⁻⁴, every mode's ratio moves by at most the largest
/// table difference times the step and its weight by at most the step (a
/// mode that leaves the bank has weight 0); at every integer the ratios
/// are the table's and every weight is 1.
#[test]
fn the_morph_is_continuous_and_exact_at_the_integers() {
    let mut modal = bank(48_000.0);
    let mut p = [0.0; PARAMETERS];
    p.copy_from_slice(&defaults());
    p[2] = 64.0;
    let explicit = [
        3.0, 0.5, 7.0, 1.0, 9.5, 2.0, 11.0, 4.0, 1.5, 6.0, 0.25, 8.0, 5.0, 10.0, 12.0, 0.75,
    ];
    p[FIXED..FIXED + RATIOS].copy_from_slice(&explicit);
    let state = |modal: &mut Modal, m: f64| -> Vec<(f64, f64)> {
        let mut q = p;
        q[1] = m.min(5.0);
        modal.globals(&q);
        (0..MAX_MODES)
            .map(|k| match k < modal.count {
                true => modal.ratio(&q, k),
                false => (f64::NAN, 0.0),
            })
            .collect()
    };
    let step = 1e-4;
    let largest = 1835.3;
    let mut previous = state(&mut modal, 0.0);
    for i in 1..=50_000 {
        let m = i as f64 / 10_000.0;
        let now = state(&mut modal, m);
        for k in 0..MAX_MODES {
            let ((r0, w0), (r1, w1)) = (previous[k], now[k]);
            assert!(
                (w1 - w0).abs() <= step * (1.0 + 1e-6),
                "weight, mode {k} at {m}"
            );
            if w0 > 0.0 && w1 > 0.0 {
                assert!(
                    (r1 - r0).abs() <= largest * step * 1.01,
                    "ratio, mode {k} at {m}"
                );
            }
        }
        if i % 10_000 == 0 {
            let material = m.round();
            for (k, &(r, w)) in now.iter().enumerate().take(modal.count) {
                assert_eq!(r, mode_ratio(material, k, &explicit).unwrap());
                assert_eq!(w, 1.0);
            }
        }
        previous = now;
    }
}
