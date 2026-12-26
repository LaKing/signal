//! Parameters that move: contraction, fades and the cache.

use signal_core::RngStream;

use super::{ROWS, bank, defaults, run, step, uniform};
use crate::modal::{
    DAMPING_TILT, DECAY_FACTOR, DESCRIPTOR, FIXED, FREQ_FACTOR, GAIN, GAIN_FACTOR, INHARMONICITY,
    MAX_MODES, Modal, Mode, PARAMETERS, RATIOS, RHO_MAX, SPREAD,
};
use crate::testing::stream;

/// The parameters of frame `n` of a random modulation: every parameter
/// anywhere in its range.
fn random_parameters(s: &mut RngStream) -> Vec<f64> {
    DESCRIPTOR
        .parameters
        .iter()
        .enumerate()
        .map(|(i, d)| match i {
            // freq within the audible band, so modes ring.
            0 => uniform(s, 20.0, 20_000.0),
            _ => uniform(s, d.range.min, d.range.max),
        })
        .collect()
}

/// T-M4 (AC1, AC6, AC10): under modulation of every parameter and vector
/// row on every frame, at 44.1, 48, 96 and 192 kHz: every stored radius is
/// below 1; every mode's state stays within the uniform contraction bound
/// `B[n] = (ρ̄·B[n−1] + Ḡ·X)·(1 + 4ε)`, ρ̄ the largest stored radius so far
/// and Ḡ the largest `|gc| + |gs|` (≥ |g|) so far; the output is
/// `clamp(gain·Σ W_k·v_k, ±10⁶)` exactly; and the corner of the largest
/// gain (decay 60 s × 64, law 0, `mode_gain` 16, `gain` 4) reaches the
/// clamp. The auditor's case (60 s of accumulation, then 0.01 s) is the
/// first second.
#[test]
fn modulation_stays_within_the_contraction_bound() {
    for sample_rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        let mut s = stream(sample_rate as u64);
        let mut modal = bank(sample_rate);
        let frames = 6000;
        let mut bound = [0.0f64; MAX_MODES];
        let mut rho_max = [0.0f64; MAX_MODES];
        let mut g_max = [0.0f64; MAX_MODES];
        let mut x_max = 0.0f64;
        let mut clamped = false;
        for n in 0..frames {
            let (p, rows, x) = match n {
                // The auditor's case: one 12 kHz mode accumulates at
                // decay 60 s under a unit quadrature input, then the
                // decay drops to 0.01 s.
                0..1500 => {
                    let mut p = defaults();
                    (p[0], p[1], p[2], p[3], p[5]) = (12_000.0, 0.0, 1.0, 60.0, 0.5);
                    if n >= 1000 {
                        p[3] = 0.01;
                    }
                    let x = libm::sin(std::f64::consts::TAU * 12_000.0 * n as f64 / sample_rate);
                    (p, vec![0.0; ROWS], if n < 1000 { x } else { 0.0 })
                }
                // The largest-gain corner, unit input: `freq` 10⁷ brought
                // to 20 kHz by `mode_freq` (the density stays that of
                // 10⁷), `mode_gain` 16, `mode_decay` 64, `gain` 4, driven
                // at resonance.
                1500..3000 => {
                    let mut p = defaults();
                    (p[0], p[1], p[2], p[3], p[4], p[GAIN]) = (1e7, 0.0, 64.0, 60.0, 0.0, 4.0);
                    let mut rows = vec![0.0; ROWS];
                    rows[0] = -0.998;
                    rows[MAX_MODES..2 * MAX_MODES].fill(15.0);
                    rows[2 * MAX_MODES..].fill(63.0);
                    let x = libm::sin(std::f64::consts::TAU * 20_000.0 * n as f64 / sample_rate);
                    (p, rows, x)
                }
                _ => {
                    let rows = (0..ROWS).map(|_| uniform(&mut s, -2.0, 20.0)).collect();
                    (random_parameters(&mut s), rows, uniform(&mut s, -1.0, 1.0))
                }
            };
            let y = step(&mut modal, &p, x, &rows);
            x_max = x_max.max(x.abs());
            let mut sum = 0.0;
            for k in 0..modal.count {
                let m = modal.modes[k];
                assert!(m.rho < 1.0, "ρ at {sample_rate} Hz, frame {n}");
                rho_max[k] = rho_max[k].max(m.rho);
                g_max[k] = g_max[k].max(m.gc.abs() + m.gs.abs());
                bound[k] = (rho_max[k] * bound[k] + g_max[k] * x_max) * (1.0 + 4.0 * f64::EPSILON);
                let (u, v) = modal.state[k];
                assert!(
                    libm::sqrt(u * u + v * v) <= bound[k] * (1.0 + 1e-12),
                    "state of mode {k} at {sample_rate} Hz, frame {n}"
                );
                sum += m.weight * v;
            }
            let expected = (p[GAIN] * sum).clamp(-1e6, 1e6);
            assert_eq!(y.to_bits(), expected.to_bits(), "output, frame {n}");
            clamped |= y.abs() == 1e6;
        }
        assert!(clamped, "the corner reaches the clamp at {sample_rate} Hz");
    }
}

/// T-M5 (AC6): ρ < 1 at the extreme corners (the smallest ratio, the
/// largest law and decay, `mode_decay` 64, 192 kHz), and the clamp to
/// 1 − 10⁻¹³ leaves the most extreme radius of the bank before M2.10-8
/// unchanged.
#[test]
fn every_radius_is_below_one() {
    let sr = 192_000.0;
    let before = libm::pow(10.0, -3.0 * libm::pow(0.01, 3.0) / (60.0 * sr));
    assert!(before < RHO_MAX, "{before}");
    let mut modal = bank(sr);
    let mut p = [0.0; PARAMETERS];
    p.copy_from_slice(&defaults());
    (p[1], p[2], p[3], p[4]) = (5.0, 16.0, 60.0, 3.0);
    p[FIXED..FIXED + RATIOS].fill(0.01);
    modal.params = Some(p);
    modal.globals(&p);
    for k in 0..modal.count {
        modal.visit(&p, k, [16.0, 16.0, 64.0]);
        let m = modal.modes[k];
        assert!(
            m.rho < 1.0 && m.rc * m.rc + m.rs * m.rs < 1.0,
            "mode {k}: {}",
            m.rho
        );
    }
    modal.visit(&p, 0, [1.0; 3]);
    assert_eq!(modal.modes[0].rho, before);
}

/// T-M5(ii) (review of M2.10-8): at random corners of every parameter and
/// row (each at a limit of its range, the rows at their factors' limits)
/// at 44.1–192 kHz, every radius is at most `1 − 10⁻¹³` and one step of
/// the recurrence, as `process` rounds it, shrinks `|z|²` for unit
/// states in every direction, so rounding never makes a mode grow.
#[test]
fn every_rounded_step_contracts_at_the_corners() {
    let mut s = stream(41);
    let pick = |s: &mut RngStream, lo: f64, hi: f64| if s.next_f64() < 0.5 { lo } else { hi };
    for sr in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        let mut modal = bank(sr);
        for _ in 0..400 {
            let mut p = [0.0; PARAMETERS];
            for (i, d) in DESCRIPTOR.parameters.iter().enumerate() {
                p[i] = pick(&mut s, d.range.min, d.range.max);
            }
            p[0] = pick(&mut s, 1.0, 20_000.0);
            p[1] = libm::floor(uniform(&mut s, 0.0, 6.0)).min(5.0);
            p[2] = 64.0;
            modal.params = Some(p);
            modal.globals(&p);
            for k in 0..modal.count {
                let factors = [
                    pick(&mut s, FREQ_FACTOR.0, FREQ_FACTOR.1),
                    pick(&mut s, GAIN_FACTOR.0, GAIN_FACTOR.1),
                    pick(&mut s, DECAY_FACTOR.0, DECAY_FACTOR.1),
                ];
                modal.modes[k].valid = false;
                modal.visit(&p, k, factors);
                let m = modal.modes[k];
                assert!(m.rho <= RHO_MAX, "ρ {} at {sr} Hz", m.rho);
                for (u, v) in [(1.0, 0.0), (0.0, 1.0), (0.6, 0.8), (-0.8, 0.6)] {
                    let next_u: f64 = m.rc * u - m.rs * v;
                    let next_v: f64 = m.rs * u + m.rc * v;
                    assert!(
                        next_u * next_u + next_v * next_v < u * u + v * v,
                        "mode {k} at {sr} Hz grows: ρ {}",
                        m.rho
                    );
                }
            }
        }
    }
}

/// Review of M2.10-8 (Nyquist): a ringing mode moved to `0.49·sr` or
/// above is heard with the fade `h_k` and not at all from Nyquist up,
/// whatever moves it. (1) A single 10 kHz mode at 48 kHz, rung by an
/// impulse, then `freq` held at 0.495·sr: the output is exactly
/// `h·v = ½·v`; at 0.5·sr, 0.6·sr and 1.3·sr exactly 0 while the state
/// still rings. (2) The same mode swept at audio rate from 0.4·sr to
/// 0.7·sr over 2000 frames, at 44.1–192 kHz: no output at all on the
/// frames above Nyquist (the alias the bank before produced), and no
/// sample beyond the unfaded mode's within the band. (3) `inharmonicity`
/// and `mode_freq` pushing a ringing string's upper modes past Nyquist:
/// those modes keep their state and contribute exactly 0.
#[test]
fn modes_moved_past_nyquist_fade_out() {
    let sr = 48_000.0;
    let ring = |modal: &mut Modal, p: &mut Vec<f64>, freq: f64| {
        (p[0], p[1], p[2], p[3], p[4], p[5]) = (freq, 0.0, 1.0, 60.0, 0.0, 0.5);
        step(modal, p, 1.0, &[]);
        for _ in 0..200 {
            step(modal, p, 0.0, &[]);
        }
    };
    // (1)
    for (at, fade) in [(0.495, 0.5), (0.5, 0.0), (0.6, 0.0), (1.3, 0.0)] {
        let mut modal = bank(sr);
        let mut p = defaults();
        ring(&mut modal, &mut p, 10_000.0);
        p[0] = at * sr;
        for n in 0..500 {
            let y = step(&mut modal, &p, 0.0, &[]);
            let v = modal.state[0].1;
            assert!(modal.state[0] != (0.0, 0.0), "still ringing");
            assert!(
                (y - fade * v).abs() <= 1e-15 * v.abs(),
                "{at}·sr, frame {n}: {y} vs {}",
                fade * v
            );
            if fade == 0.0 {
                assert_eq!(y, 0.0);
            }
        }
    }
    // (2)
    for sr in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        let mut modal = bank(sr);
        let mut p = defaults();
        ring(&mut modal, &mut p, 0.4 * sr);
        let mut aliased = 0.0;
        for n in 0..2000 {
            let f = sr * (0.4 + 0.3 * n as f64 / 2000.0);
            p[0] = f;
            let y = step(&mut modal, &p, 0.0, &[]);
            let v = modal.state[0].1;
            assert!(y.abs() <= v.abs(), "{sr} Hz, frame {n}");
            if f >= 0.5 * sr {
                aliased += y * y;
            }
        }
        assert_eq!(aliased, 0.0, "{sr} Hz: energy above Nyquist");
    }
    // (3) A 3 kHz string of 16 modes rung, then B = 0.1 (mode k at
    // 3k·√((1 + 0.1k²)/1.1) kHz: modes 5 and up pass 24 kHz) and mode 3's
    // `mode_freq` 7 (×8: 72 kHz).
    let mut modal = bank(sr);
    let mut p = defaults();
    (p[0], p[1], p[2], p[3], p[4]) = (3000.0, 0.0, 16.0, 60.0, 0.0);
    step(&mut modal, &p, 1.0, &[]);
    p[INHARMONICITY] = 0.1;
    let mut rows = vec![0.0; ROWS];
    rows[2] = 7.0;
    for _ in 0..200 {
        let y = step(&mut modal, &p, 0.0, &rows);
        let mut heard = 0.0;
        for k in 0..modal.count {
            let m = modal.modes[k];
            if m.f >= 0.5 * sr {
                assert_eq!(m.weight, 0.0, "mode {}", k + 1);
            } else {
                heard += m.weight * modal.state[k].1;
            }
        }
        assert_eq!(y.to_bits(), heard.to_bits());
    }
    // Modes 3 and 7 (9 and 21 kHz, below the cutoff, so rung) now ring
    // above Nyquist, unheard.
    for k in [2, 6] {
        assert!(modal.modes[k].f >= 0.5 * sr, "mode {}", k + 1);
        assert!(modal.state[k] != (0.0, 0.0), "mode {} rings", k + 1);
    }
}

/// T-M6 (AC1, AC10): a change of frequency keeps the state (with no
/// input, `|z|` falls by exactly ρ across the change), and a modulated
/// bank renders the same in calls of 1, 7 and 256 frames.
#[test]
fn coefficient_changes_keep_the_state_and_any_call_size_renders_alike() {
    let sample_rate = 48_000.0;
    let mut modal = bank(sample_rate);
    let mut p = defaults();
    (p[0], p[1], p[2]) = (300.0, 0.0, 1.0);
    step(&mut modal, &p, 1.0, &[]);
    for _ in 0..499 {
        step(&mut modal, &p, 0.0, &[]);
    }
    let (u, v) = modal.state[0];
    let before = libm::sqrt(u * u + v * v);
    p[0] = 900.0;
    step(&mut modal, &p, 0.0, &[]);
    let (u, v) = modal.state[0];
    let after = libm::sqrt(u * u + v * v);
    let rho = modal.modes[0].rho;
    assert!(
        (after / (rho * before) - 1.0).abs() < 1e-12,
        "{after} vs {}",
        rho * before
    );

    let frames = 2000;
    let mut s = stream(5);
    let mut lanes: Vec<Vec<f64>> = vec![Vec::new(); PARAMETERS];
    for _ in 0..frames {
        for (lane, v) in lanes.iter_mut().zip(random_parameters(&mut s)) {
            lane.push(v);
        }
    }
    let rows: Vec<Vec<f64>> = (0..ROWS)
        .map(|_| (0..frames).map(|_| uniform(&mut s, -1.0, 2.0)).collect())
        .collect();
    let x: Vec<f64> = (0..frames).map(|_| uniform(&mut s, -1.0, 1.0)).collect();
    let reference = run(&mut bank(sample_rate), &lanes, &x, &rows, 1);
    for block in [7, 256] {
        assert_eq!(
            run(&mut bank(sample_rate), &lanes, &x, &rows, block),
            reference
        );
    }
}

/// A scripted modulation: on frame `n`, sets the parameters and rows and
/// returns the input.
pub(super) type Script<'a> = dyn FnMut(usize, &mut Vec<f64>, &mut Vec<f64>) -> f64 + 'a;

/// Runs `frames` of a scripted modulation through a cached bank and an
/// oracle that recomputes every mode from scratch on every frame, and
/// asserts the same output and the same coefficients on every frame.
/// Returns the cached bank's coefficients per frame.
fn against_the_oracle(
    sample_rate: f64,
    frames: usize,
    script: &mut Script<'_>,
) -> Vec<[Mode; MAX_MODES]> {
    let mut cached = bank(sample_rate);
    let mut oracle = bank(sample_rate);
    oracle.force = true;
    let mut p = defaults();
    let mut rows = vec![0.0; ROWS];
    let mut history = Vec::with_capacity(frames);
    for n in 0..frames {
        let x = script(n, &mut p, &mut rows);
        let a = step(&mut cached, &p, x, &rows);
        let b = step(&mut oracle, &p, x, &rows);
        assert_eq!(a.to_bits(), b.to_bits(), "output, frame {n}");
        assert_eq!(cached.count, oracle.count);
        for k in 0..cached.count {
            let (c, o) = (cached.modes[k], oracle.modes[k]);
            let bits = |m: Mode| [m.rc, m.rs, m.gc, m.gs, m.weight].map(f64::to_bits);
            assert_eq!(bits(c), bits(o), "coefficients of mode {k}, frame {n}");
        }
        history.push(cached.modes);
    }
    history
}

/// T-M7 (AC5): the cache never leaves a coefficient stale. Random
/// piecewise-constant lanes on every parameter and row, and the targeted
/// cases, match an oracle that recomputes every mode on every frame; and
/// in each targeted case the coefficient that must change does: (i) an
/// explicit ratio at law 1 changes ρ; (ii) a material change moves a
/// mode across 0.49·sr; (iii) a `mode_freq` row, inharmonicity or spread
/// does; (iv) a frequency change changes the excitation (density); (v) one
/// `mode_decay` row changes only that mode's ρ; (vi) an explicit ratio
/// between the bell and the explicit ratios; (vii) `freq` changes ρ only
/// while `damping_tilt` ≠ 0; (viii) a material change reaches the weight.
#[test]
fn the_cache_matches_a_full_recomputation() {
    let sr = 48_000.0;
    let mut s = stream(17);
    let mut lanes_now = random_parameters(&mut s);
    against_the_oracle(sr, 4000, &mut |n, p, rows| {
        if n % 37 == 0 {
            let i = (s.next_f64() * PARAMETERS as f64) as usize;
            lanes_now[i] = random_parameters(&mut s)[i];
        }
        if n % 53 == 0 {
            let r = (s.next_f64() * ROWS as f64) as usize;
            rows[r] = uniform(&mut s, -2.0, 4.0);
        }
        p.copy_from_slice(&lanes_now);
        if n % 500 == 0 { 1.0 } else { 0.0 }
    });

    let changed = |history: &[[Mode; MAX_MODES]], k: usize, at: usize, f: fn(&Mode) -> f64| {
        f(&history[at][k]).to_bits() != f(&history[at - 1][k]).to_bits()
    };
    // (i)
    let h = against_the_oracle(sr, 20, &mut |n, p, _| {
        (p[1], p[4]) = (5.0, 1.0);
        p[FIXED] = if n < 10 { 1.0 } else { 2.0 };
        0.0
    });
    assert!(changed(&h, 0, 10, |m| m.rho));
    // (ii) string mode 4 at 12 kHz, bar mode 4 at 26.8 kHz ≥ 23.52 kHz.
    let h = against_the_oracle(sr, 20, &mut |n, p, _| {
        (p[0], p[1]) = (3000.0, if n < 10 { 0.0 } else { 1.0 });
        0.0
    });
    assert!(h[9][3].gs != 0.0 && h[10][3].gs == 0.0);
    // (iii) mode 4 pushed over the cutoff by its row, by inharmonicity
    // and by spread.
    for (i, script) in [0, 1, 2].into_iter().zip([
        (|n: usize, p: &mut Vec<f64>, rows: &mut Vec<f64>| {
            (p[0], p[1]) = (3000.0, 0.0);
            rows[3] = if n < 10 { 0.0 } else { 1.0 };
        }) as fn(usize, &mut Vec<f64>, &mut Vec<f64>),
        |n, p, _| {
            (p[0], p[1]) = (5800.0, 0.0);
            p[INHARMONICITY] = if n < 10 { 0.0 } else { 0.1 };
        },
        |n, p, _| {
            (p[0], p[1]) = (5850.0, 0.0);
            p[SPREAD] = if n < 10 { 0.0 } else { 0.1 };
        },
    ]) {
        let h = against_the_oracle(sr, 20, &mut |n, p, rows| {
            script(n, p, rows);
            0.0
        });
        if i < 2 {
            assert!(h[9][3].gs != 0.0 && h[10][3].gs == 0.0, "case (iii) {i}");
        } else {
            // Spread moves mode 4 by up to 10 %: whichever way, it moves.
            assert!(changed(&h, 3, 10, |m| m.rc), "case (iii) spread");
        }
    }
    // (iv)
    let h = against_the_oracle(sr, 20, &mut |n, p, _| {
        p[0] = if n < 10 { 220.0 } else { 330.0 };
        0.0
    });
    assert!(changed(&h, 0, 10, |m| m.gc));
    // (v)
    let h = against_the_oracle(sr, 20, &mut |n, _, rows| {
        rows[2 * MAX_MODES + 2] = if n < 10 { 0.0 } else { 1.0 };
        0.0
    });
    assert!(changed(&h, 2, 10, |m| m.rho));
    assert!(
        (0..16)
            .filter(|&k| k != 2)
            .all(|k| !changed(&h, k, 10, |m| m.rho))
    );
    // (vi)
    let h = against_the_oracle(sr, 20, &mut |n, p, _| {
        p[1] = 4.5;
        p[FIXED] = if n < 10 { 1.0 } else { 3.0 };
        0.0
    });
    assert!(changed(&h, 0, 10, |m| m.rc));
    // (vii)
    for tau in [0.0, 1.0] {
        let h = against_the_oracle(sr, 20, &mut |n, p, _| {
            p[DAMPING_TILT] = tau;
            p[0] = if n < 10 { 220.0 } else { 330.0 };
            0.0
        });
        assert_eq!(changed(&h, 0, 10, |m| m.rho), tau != 0.0, "τ {tau}");
    }
    // (viii)
    let h = against_the_oracle(sr, 20, &mut |n, p, _| {
        (p[1], p[2]) = (if n < 10 { 3.5 } else { 3.6 }, 64.0);
        0.0
    });
    assert!(changed(&h, 20, 10, |m| m.weight));
}

/// T-M8(i) (AC2): a ringing mode fades out continuously where the morph
/// removes it. Only membrane mode 13 is excited (the other rows of
/// `mode_gain` −1), then, with no input, `material` is held at 4 − δ:
/// the mode is heard at no more than δ times its amplitude, and at 4 not
/// at all.
#[test]
fn a_removed_mode_fades_out_with_the_morph() {
    let sr = 48_000.0;
    let excite = |modal: &mut Modal, p: &mut Vec<f64>| {
        (p[0], p[1], p[2], p[3], p[4], p[5]) = (110.0, 3.0, 64.0, 60.0, 0.0, 1.0 / 26.0);
        let mut rows = vec![0.0; ROWS];
        rows[MAX_MODES..2 * MAX_MODES].fill(-1.0);
        rows[MAX_MODES + 12] = 0.0;
        step(modal, p, 1.0, &rows);
        rows
    };
    let mut reference = bank(sr);
    let mut p = defaults();
    let rows = excite(&mut reference, &mut p);
    let peak = (0..1000)
        .map(|_| step(&mut reference, &p, 0.0, &rows).abs())
        .fold(0.0, f64::max);
    assert!(peak > 0.0);
    for delta in [1e-2, 1e-4, 1e-6, 0.0] {
        let mut modal = bank(sr);
        let mut p = defaults();
        let rows = excite(&mut modal, &mut p);
        p[1] = 4.0 - delta;
        for n in 0..1000 {
            let y = step(&mut modal, &p, 0.0, &rows);
            assert!(
                y.abs() <= delta * peak * (1.0 + 1e-6),
                "δ {delta}, frame {n}: {y}"
            );
        }
    }
}
