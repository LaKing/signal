//! Non-finite values, and the cost of a recomputation.

use super::legacy::Legacy;
use super::{ROWS, bank, defaults, lanes, run, step, uniform};
use crate::modal::{
    BRIGHTNESS, DAMPING_TILT, FIXED, GAIN, INHARMONICITY, MAX_MODES, Modal, PARAMETERS, PICKUP_MIX,
    SPREAD,
};
use crate::testing::stream;

/// T-M8(ii) (AC2): every boundary, pre-excited, with no input and
/// `material` ramping by ±10⁻⁵ per frame across it, at 48 and 192 kHz:
/// on every frame `|Δy| ≤ Σ|W_k[n]|·|Δv_k| + 2·10⁻⁵·Σ|v_k[n−1]| + 10⁻¹²`.
/// At 4, where the number of modes changes, only the modes that leave
/// are excited (13–64 from below, 13–16 from above), so a hard cut-off,
/// a jump of |Σ v_k| over them, fails it; every case also runs with only
/// mode 13.
#[test]
fn the_output_is_continuous_across_every_boundary() {
    for sr in [48_000.0, 192_000.0] {
        let mut cases = Vec::new();
        for boundary in [1.0, 2.0, 3.0] {
            cases.push((boundary, 1.0, 0..64));
            cases.push((boundary, -1.0, 0..64));
        }
        cases.push((4.0, 1.0, 12..64));
        cases.push((4.0, -1.0, 12..16));
        cases.push((4.0, 1.0, 12..13));
        cases.push((4.0, -1.0, 12..13));
        for (boundary, direction, excited) in cases {
            let mut modal = bank(sr);
            let mut p = defaults();
            (p[0], p[2], p[3], p[4], p[5]) = (110.0, 64.0, 60.0, 0.0, 0.37);
            let start = boundary - direction * 0.002;
            p[1] = start;
            let mut rows = vec![0.0; ROWS];
            rows[MAX_MODES..2 * MAX_MODES].fill(-1.0);
            for k in excited.clone() {
                rows[MAX_MODES + k] = 0.0;
            }
            let mut y0 = step(&mut modal, &p, 1.0, &rows);
            let mut v0: Vec<f64> = modal.state.iter().map(|s| s.1).collect();
            let mut crossed = false;
            for n in 1..=400 {
                p[1] = start + direction * n as f64 * 1e-5;
                let y = step(&mut modal, &p, 0.0, &rows);
                let v: Vec<f64> = modal.state.iter().map(|s| s.1).collect();
                let heard = |k: usize| match k < modal.count {
                    true => modal.modes[k].weight,
                    false => 0.0,
                };
                let bound: f64 = (0..MAX_MODES)
                    .map(|k| heard(k).abs() * (v[k] - v0[k]).abs() + 2e-5 * v0[k].abs())
                    .sum::<f64>()
                    + 1e-12;
                assert!(
                    (y - y0).abs() <= bound,
                    "{sr} Hz, boundary {boundary}, direction {direction}, modes \
                         {excited:?}, frame {n}: |Δy| {} > {bound}",
                    (y - y0).abs()
                );
                crossed |= (p[1] - boundary) * direction >= 0.0;
                (y0, v0) = (y, v);
            }
            assert!(crossed);
        }
    }
}

/// T-M9 (AC6, auditor-1-006, -007): non-finite and overflowing values.
/// (1) The auditor's case, a finite 10³⁰⁸ input at `freq` 10⁶ with
/// `mode_freq` −1 (θ = 0) and `mode_gain` 15, then silence; (2) single
/// input frames of ±∞ and NaN: the state stays finite and the output
/// within ±10⁶. (3) A NaN on one frame of every parameter and row: the
/// output stays finite and within ±10⁶; `freq`, `material`, `modes` and
/// a NaN `law` on a single mode of ratio 1 are bit-identical to the bank
/// before M2.10-8; every added parameter, `gain` included, renders as at
/// its default; a NaN `decay_s` or `position` silences the modes.
#[test]
fn non_finite_values_keep_the_bank_finite() {
    let sr = 48_000.0;
    let frames = 4800;
    let corner = || {
        let mut p = defaults();
        (p[0], p[1], p[2], p[5]) = (1e6, 0.0, 1.0, 0.5);
        let mut rows = vec![0.0; ROWS];
        rows[0] = -1.0;
        rows[MAX_MODES] = 15.0;
        (p, rows)
    };
    let finite = |modal: &Modal, y: f64, what: &str| {
        assert!(y.is_finite() && y.abs() <= 1e6, "{what}: output {y}");
        assert!(
            modal
                .state
                .iter()
                .all(|(u, v)| u.is_finite() && v.is_finite()),
            "{what}: state"
        );
    };
    for first in [1e308, f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        for at_corner in [true, false] {
            let mut modal = bank(sr);
            let (p, rows) = if at_corner {
                corner()
            } else {
                (defaults(), Vec::new())
            };
            for n in 0..frames {
                let y = step(&mut modal, &p, if n == 0 { first } else { 0.0 }, &rows);
                finite(
                    &modal,
                    y,
                    &format!("input {first}, corner {at_corner}, frame {n}"),
                );
            }
        }
    }

    let mut x = vec![0.0; frames];
    x[0] = 1.0;
    let with_nan = |i: usize| {
        let mut l = lanes(frames, &[(2, 8.0)]);
        l[i][100] = f64::NAN;
        l
    };
    for i in 0..PARAMETERS {
        let l = with_nan(i);
        let mut modal = bank(sr);
        let y = run(&mut modal, &l, &x, &[], 1);
        assert!(
            y.iter().all(|y| y.is_finite() && y.abs() <= 1e6),
            "NaN on parameter {i}"
        );
        if [0, 1, 2].contains(&i) {
            let mut legacy = Legacy::new(sr);
            for n in 0..frames {
                let p: Vec<f64> = l.iter().map(|l| l[n]).collect();
                assert_eq!(
                    y[n].to_bits(),
                    legacy.frame(&p, x[n]).to_bits(),
                    "parameter {i}, frame {n}"
                );
            }
        }
        if i >= INHARMONICITY {
            let plain = run(&mut bank(sr), &lanes(frames, &[(2, 8.0)]), &x, &[], 1);
            assert_eq!(y, plain, "added parameter {i}");
        }
        if i == 3 || i == 5 {
            let mut modal = bank(sr);
            let mut p = defaults();
            p[2] = 8.0;
            step(&mut modal, &p, 1.0, &[]);
            p[i] = f64::NAN;
            step(&mut modal, &p, 0.0, &[]);
            assert!(
                modal.modes[..8].iter().all(|m| m.rc == 0.0 && m.gs == 0.0),
                "parameter {i}"
            );
        }
    }
    // law NaN on a single mode of ratio 1: pow(1, NaN) = 1, as before.
    let l = {
        let mut l = lanes(frames, &[(1, 0.0), (2, 1.0)]);
        l[4][100] = f64::NAN;
        l
    };
    let mut modal = bank(sr);
    let y = run(&mut modal, &l, &x, &[], 1);
    let mut legacy = Legacy::new(sr);
    for n in 0..frames {
        let p: Vec<f64> = l.iter().map(|l| l[n]).collect();
        assert_eq!(y[n].to_bits(), legacy.frame(&p, x[n]).to_bits());
    }
    assert_eq!(modal.guards, 0);
    for r in [0, MAX_MODES, 2 * MAX_MODES, 7, MAX_MODES + 7] {
        let mut rows = vec![vec![0.0; frames]; ROWS];
        rows[r][100] = f64::NAN;
        let y = run(&mut bank(sr), &lanes(frames, &[(2, 8.0)]), &x, &rows, 1);
        let plain = run(&mut bank(sr), &lanes(frames, &[(2, 8.0)]), &x, &[], 1);
        assert_eq!(y, plain, "NaN row {r}");
    }
}

/// T-M9(5) (auditor-2-g3-identity-argument): against the bank before
/// M2.10-8, the output is bit-identical on every frame before the old
/// bank's first fault (a value that is not finite or beyond ±10⁶), for
/// the auditor's corner and for random runs mixing inputs of 10³⁰⁰, ±∞,
/// NaN and NaN `decay_s`, `position` or `law` (with 8 modes); every run
/// has such a fault.
#[test]
fn the_output_matches_the_bank_before_until_its_first_fault() {
    let sr = 48_000.0;
    let mut s = stream(23);
    for case in 0..24 {
        let frames = 3000;
        let mut lanes = lanes(frames, &[(2, 8.0)]);
        let mut x: Vec<f64> = (0..frames).map(|_| uniform(&mut s, -1.0, 1.0)).collect();
        let at = 200 + (s.next_f64() * 2500.0) as usize;
        match case % 6 {
            0 => x[at] = 1e300,
            1 => x[at] = f64::INFINITY,
            2 => x[at] = f64::NAN,
            3 => lanes[3][at] = f64::NAN,
            4 => lanes[5][at] = f64::NAN,
            _ => lanes[4][at] = f64::NAN,
        }
        let mut legacy = Legacy::new(sr);
        let mut modal = bank(sr);
        let y = run(&mut modal, &lanes, &x, &[], 1);
        let mut fault = None;
        for n in 0..frames {
            let p: Vec<f64> = lanes.iter().map(|l| l[n]).collect();
            let old = legacy.frame(&p, x[n]);
            if !old.is_finite() || old.abs() > 1e6 {
                fault = Some(n);
                break;
            }
            assert_eq!(y[n].to_bits(), old.to_bits(), "case {case}, frame {n}");
        }
        assert!(fault.is_some(), "case {case} never faults the bank before");
        assert!(
            y.iter().all(|y| y.is_finite() && y.abs() <= 1e6),
            "case {case}"
        );
    }
    // A finite 10³⁰⁸ input (the auditor's input; its corner needs
    // `mode_freq`, which the old bank lacks): the old bank faults on the
    // input frame, and the new one stays finite.
    let mut legacy = Legacy::new(sr);
    let p = defaults();
    let old = legacy.frame(&p, 1e308);
    assert!(!old.is_finite() || old.abs() > 1e6);
    let y = step(&mut bank(sr), &p, 1e308, &[]);
    assert!(y.is_finite() && y.abs() <= 1e6);
}

/// AC5 (auditor-1-008): coefficients are recomputed only for the modes
/// whose inputs changed. With 16 explicit modes, counting the modes
/// visited and the modes whose coefficients were rebuilt: held
/// parameters, none; `ratio_1`, mode 1; `gain`, none; `freq`, every
/// sounding mode; one `mode_decay` row, its mode; `modes` 16 → 15, none;
/// 15 → 16 with nothing changed, mode 16 visited and not rebuilt; 12 → 16
/// after a `freq` change while modes 13–16 were dormant, those four, and
/// their coefficients then equal a recomputation from scratch; `ratio_1`
/// under the bar table, none.
#[test]
fn only_the_modes_whose_inputs_changed_are_recomputed() {
    let mut modal = bank(48_000.0);
    let mut p = defaults();
    (p[1], p[2]) = (5.0, 16.0);
    let mut rows = vec![0.0; ROWS];
    step(&mut modal, &p, 1.0, &rows);
    assert_eq!(modal.count, 16);
    // (modes visited, modes whose coefficients were rebuilt) by one frame.
    let count = |modal: &mut Modal, p: &[f64], rows: &[f64]| {
        let (visits, rebuilds) = (modal.visits, modal.rebuilds);
        step(modal, p, 0.0, rows);
        (modal.visits - visits, modal.rebuilds - rebuilds)
    };
    assert_eq!(count(&mut modal, &p, &rows), (0, 0), "held");
    p[FIXED] = 1.5;
    assert_eq!(count(&mut modal, &p, &rows), (1, 1), "ratio_1");
    p[GAIN] = 2.0;
    assert_eq!(count(&mut modal, &p, &rows), (0, 0), "gain");
    p[0] = 330.0;
    assert_eq!(count(&mut modal, &p, &rows), (16, 16), "freq");
    rows[2 * MAX_MODES + 3] = 1.0;
    assert_eq!(count(&mut modal, &p, &rows), (1, 1), "one mode_decay row");
    // `modes` changes only the count: fewer visits nothing; more visits
    // only the returning modes, which rebuild only if something they
    // depend on changed while they were dormant.
    p[2] = 15.0;
    assert_eq!(count(&mut modal, &p, &rows), (0, 0), "modes 16 → 15");
    p[2] = 16.0;
    assert_eq!(
        count(&mut modal, &p, &rows),
        (1, 0),
        "modes 15 → 16, unchanged"
    );
    p[2] = 12.0;
    assert_eq!(count(&mut modal, &p, &rows), (0, 0), "modes 16 → 12");
    p[0] = 440.0;
    assert_eq!(
        count(&mut modal, &p, &rows),
        (12, 12),
        "freq with 12 sounding"
    );
    p[2] = 16.0;
    assert_eq!(
        count(&mut modal, &p, &rows),
        (4, 4),
        "modes 12 → 16 after freq"
    );
    // A global parameter visits every mode but rebuilds only the modes
    // whose derived inputs moved: inharmonicity leaves mode 1 at `freq`
    // (√((1 + B)/(1 + B)) = 1), so 15 of 16 rebuild.
    p[INHARMONICITY] = 0.01;
    assert_eq!(count(&mut modal, &p, &rows), (16, 15), "inharmonicity");
    p[1] = 1.0;
    assert_eq!(count(&mut modal, &p, &rows), (16, 16), "material");
    p[FIXED] = 2.5;
    assert_eq!(
        count(&mut modal, &p, &rows),
        (0, 0),
        "ratio_1 under the bar"
    );
    // The skipped visits changed nothing: the same lanes from scratch.
    let mut oracle = bank(48_000.0);
    oracle.force = true;
    let a = step(&mut modal, &p, 0.5, &rows);
    let b = {
        let mut q = defaults();
        (q[1], q[2]) = (5.0, 16.0);
        step(&mut oracle, &q, 1.0, &vec![0.0; ROWS]);
        step(&mut oracle, &p, 0.5, &rows)
    };
    let bits = |m: &Modal| -> Vec<[u64; 5]> {
        m.modes[..m.count]
            .iter()
            .map(|m| [m.rc, m.rs, m.gc, m.gs, m.weight].map(f64::to_bits))
            .collect()
    };
    assert_eq!(bits(&modal), bits(&oracle));
    assert!(a.is_finite() && b.is_finite());
}

/// T-M9(6) (auditor-2-nan-compare-bitwise): a persistent NaN recomputes
/// once, not on every frame.
#[test]
fn a_persistent_nan_recomputes_once() {
    let mut modal = bank(48_000.0);
    let mut p = defaults();
    step(&mut modal, &p, 1.0, &[]);
    let start = modal.recomputes;
    p[3] = f64::NAN;
    let mut rows = vec![0.0; ROWS];
    rows[5] = f64::NAN;
    for _ in 0..1000 {
        step(&mut modal, &p, 0.0, &rows);
    }
    assert_eq!(modal.recomputes - start, 1);
}

/// AC9 (indicative, not a threshold): the cost per mode and frame,
/// static and with each group of parameters modulated, in this build.
/// `cargo test --release -p signal-std --lib -- --ignored modal_cost --nocapture`.
#[test]
#[ignore = "timing: docs/benchmarks.md, M2.10-8"]
fn modal_cost() {
    let sr = 48_000.0;
    let frames = 48_000;
    let mut s = stream(3);
    let x: Vec<f64> = (0..frames).map(|_| uniform(&mut s, -1.0, 1.0)).collect();
    let sine = |hz: f64, lo: f64, hi: f64| -> Vec<f64> {
        (0..frames)
            .map(|n| {
                let u = 0.5 + 0.5 * libm::sin(std::f64::consts::TAU * hz * n as f64 / sr);
                lo + (hi - lo) * u
            })
            .collect()
    };
    type Lanes = Vec<(usize, Vec<f64>)>;
    let groups: [(&str, Lanes); 6] = [
        ("static", vec![]),
        ("freq", vec![(0, sine(1000.0, 100.0, 400.0))]),
        ("decay_s", vec![(3, sine(1000.0, 0.5, 4.0))]),
        ("position", vec![(5, sine(1000.0, 0.1, 0.9))]),
        ("material", vec![(1, sine(1000.0, 0.0, 5.0))]),
        (
            "all",
            vec![
                (0, sine(1000.0, 100.0, 400.0)),
                (1, sine(700.0, 0.0, 5.0)),
                (3, sine(900.0, 0.5, 4.0)),
                (4, sine(800.0, 0.0, 3.0)),
                (5, sine(1100.0, 0.1, 0.9)),
                (INHARMONICITY, sine(1300.0, 0.0, 0.1)),
                (DAMPING_TILT, sine(1200.0, 0.0, 10.0)),
                (BRIGHTNESS, sine(1400.0, -1.0, 1.0)),
                (PICKUP_MIX, sine(1500.0, 0.0, 1.0)),
                (SPREAD, sine(1600.0, 0.0, 0.1)),
            ],
        ),
    ];
    for modes in [1.0, 16.0, 64.0] {
        for (name, set) in &groups {
            let mut l = lanes(frames, &[(1, 0.0), (2, modes)]);
            for (i, lane) in set {
                l[*i] = lane.clone();
            }
            let mut modal = bank(sr);
            let start = std::time::Instant::now();
            let y = run(&mut modal, &l, &x, &[], 256);
            let ns = start.elapsed().as_nanos() as f64;
            std::hint::black_box(y);
            println!(
                "modes {modes:>2}, {name:>8}: {:.1} ns per frame, {:.2} ns per mode-frame",
                ns / frames as f64,
                ns / frames as f64 / modes
            );
        }
    }
}
