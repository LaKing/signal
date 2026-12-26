//! The bank before M2.5, which integer materials still match.

use signal_core::RngStream;

use super::{ROWS, bank, defaults, run, uniform};
use crate::modal::ratios::{BAR_RATIOS, BELL_RATIOS, MEMBRANE_RATIOS, PLATE_RATIOS};
use crate::modal::{FIXED, MAX_MODES, PARAMETERS, RATIOS, nyquist_fade};
use crate::round_half_up;
use crate::svf::flush;
use crate::testing::stream;

/// The bank as it was before M2.10-8 (M2.8), verbatim but for one
/// switch: with `fade` its modes are heard with the Nyquist fade `h_k`
/// (the one intended change for parameters that move a ringing mode to
/// `0.49·sr` or above); without it, verbatim. The reference for
/// bit-identity.
pub(super) struct Legacy {
    pub(super) sample_rate: f64,
    pub(super) fade: bool,
    computed: [f64; FIXED + RATIOS],
    pub(super) count: usize,
    pub(super) modes: [(f64, f64, f64, f64); MAX_MODES],
    pub(super) heard: [f64; MAX_MODES],
    pub(super) state: [(f64, f64); MAX_MODES],
}

fn legacy_ratio(material: f64, k: usize, explicit: &[f64]) -> Option<f64> {
    match round_half_up(material) as i64 {
        0 => (k < MAX_MODES).then_some(k as f64 + 1.0),
        1 => BAR_RATIOS.get(k).copied(),
        2 => PLATE_RATIOS.get(k).copied(),
        3 => MEMBRANE_RATIOS.get(k).copied(),
        4 => BELL_RATIOS.get(k).copied(),
        _ => explicit.get(k).copied(),
    }
}

impl Legacy {
    pub(super) fn new(sample_rate: f64) -> Legacy {
        Legacy {
            sample_rate,
            fade: true,
            computed: [f64::NAN; FIXED + RATIOS],
            count: 0,
            modes: [(0.0, 0.0, 0.0, 0.0); MAX_MODES],
            heard: [1.0; MAX_MODES],
            state: [(0.0, 0.0); MAX_MODES],
        }
    }

    /// The bank before M2.10-8 exactly, without the fade.
    fn verbatim(sample_rate: f64) -> Legacy {
        Legacy {
            fade: false,
            ..Legacy::new(sample_rate)
        }
    }

    fn update(&mut self, p: &[f64; FIXED + RATIOS]) {
        let [freq, material, modes, decay_s, law, position, ..] = *p;
        let explicit = p.get(FIXED..).unwrap_or(&[]);
        let freq = freq.max(1.0);
        let wanted = (round_half_up(modes).max(1.0) as usize).min(MAX_MODES);
        let sr = self.sample_rate;
        let density = std::f64::consts::TAU * freq / sr;
        self.count = 0;
        for k in 0..wanted {
            let Some(r) = legacy_ratio(material, k, explicit) else {
                break;
            };
            let f = freq * r;
            let theta = std::f64::consts::TAU * f / sr;
            let rho = libm::pow(10.0, -3.0 * libm::pow(r, law) / (decay_s * sr));
            let amplitude = if f < 0.49 * sr {
                libm::sin(std::f64::consts::PI * (k as f64 + 1.0) * position)
            } else {
                0.0
            };
            let (cos, sin) = (libm::cos(theta), libm::sin(theta));
            let g = amplitude * density;
            self.modes[k] = (rho * cos, rho * sin, g * cos, g * sin);
            self.heard[k] = if self.fade { nyquist_fade(f, sr) } else { 1.0 };
            self.count = k + 1;
        }
    }

    /// One frame with the first 22 parameters of `p`.
    pub(super) fn frame(&mut self, p: &[f64], input: f64) -> f64 {
        let mut wanted = [0.0; FIXED + RATIOS];
        wanted.copy_from_slice(&p[..FIXED + RATIOS]);
        if wanted != self.computed {
            self.computed = wanted;
            self.update(&wanted);
        }
        let mut sum = 0.0;
        let modes = self
            .modes
            .iter()
            .zip(&self.heard)
            .zip(self.state.iter_mut());
        for ((&(rc, rs, gc, gs), &heard), (u, v)) in modes.take(self.count) {
            let next_u = flush(rc * *u - rs * *v + gc * input);
            *v = flush(rs * *u + rc * *v + gs * input);
            *u = next_u;
            // `1.0 * v` is `v`: without the fade, the verbatim sum.
            sum += heard * *v;
        }
        sum
    }
}

/// Random settings of the bank's parameters before M2.10-8 (an integer
/// material), the added ones at their defaults.
fn legacy_setting(s: &mut RngStream) -> Vec<f64> {
    let mut p = defaults();
    p[0] = uniform(s, 20.0, 6000.0);
    p[1] = libm::floor(uniform(s, 0.0, 6.0)).min(5.0);
    p[2] = libm::floor(uniform(s, 1.0, 65.0));
    p[3] = uniform(s, 0.01, 60.0);
    p[4] = uniform(s, 0.0, 3.0);
    p[5] = uniform(s, 0.01, 0.99);
    for r in &mut p[FIXED..FIXED + RATIOS] {
        *r = uniform(s, 0.01, 100.0);
    }
    p
}

/// T-M1 (AC2, AC11): with every added parameter at its default and no
/// vector rows (or rows of 0), the bank is bit-identical to the bank
/// before M2.10-8 for every integer material: static settings, settings
/// that step every few hundred frames and settings that change on every
/// frame, in calls of 1, 64 and 256 frames; and its guard never acts
/// (T-M9(4)). Where the settings move a ringing mode to `0.49·sr` or
/// above, the reference applies the Nyquist fade; with static settings
/// the fade changes nothing (the reference with it equals the verbatim
/// bank).
#[test]
fn integer_materials_are_bit_identical_to_the_bank_before() {
    let frames = 3000;
    let mut s = stream(11);
    for case in 0..18 {
        let sample_rate = [44_100.0, 48_000.0, 96_000.0][case % 3];
        // 0–5: static, one per material; 6–11 step; 12–17 every frame.
        let mut lanes: Vec<Vec<f64>> = vec![Vec::new(); PARAMETERS];
        let mut p = legacy_setting(&mut s);
        if case < 6 {
            p[1] = case as f64;
        }
        for n in 0..frames {
            if ((6..12).contains(&case) && n % 400 == 0) || case >= 12 {
                p = legacy_setting(&mut s);
            }
            for (lane, &v) in lanes.iter_mut().zip(&p) {
                lane.push(v);
            }
        }
        let x: Vec<f64> = (0..frames)
            .map(|n| match n {
                0..200 => uniform(&mut s, -1.0, 1.0),
                n if n % 700 == 0 => 1.0,
                _ => 0.0,
            })
            .collect();
        let mut legacy = Legacy::new(sample_rate);
        let mut verbatim = Legacy::verbatim(sample_rate);
        let mut crossed = false;
        let expected: Vec<f64> = (0..frames)
            .map(|n| {
                let p: Vec<f64> = lanes.iter().map(|l| l[n]).collect();
                let y = legacy.frame(&p, x[n]);
                let old = verbatim.frame(&p, x[n]);
                crossed |= y.to_bits() != old.to_bits();
                y
            })
            .collect();
        // The fade acts only where a ringing mode was moved to 0.49·sr or
        // above, which fixed parameters never do.
        if case < 6 {
            assert!(!crossed, "case {case}: the fade changed a static bank");
        }
        for (block, rows) in [(1, 0), (64, 0), (256, ROWS)] {
            let mut modal = bank(sample_rate);
            let rows = vec![vec![0.0; frames]; rows];
            let y = run(&mut modal, &lanes, &x, &rows, block);
            for n in 0..frames {
                assert_eq!(
                    y[n].to_bits(),
                    expected[n].to_bits(),
                    "case {case}, block {block}, frame {n}: {} vs {}",
                    y[n],
                    expected[n]
                );
            }
            assert_eq!(modal.guards, 0, "case {case}: the guard acted");
        }
    }
}
