//! The delay and the shaper against their natives.

use super::common::faults;
use super::{
    Case, MIDPOINT_CURVATURE, RATES, Tolerance, audio_rate, case, channels, errors, impulses,
    noise, project, render, run, run_at, saw_sweep, square,
};

/// The delay's stated tolerance for fractional and modulated delays, as a
/// factor of the input's largest magnitude: the interpolation position's
/// rounding (delay_core.toml) moves the read by about an ulp of the frame
/// count (up to 10⁶, so about 1e-10 of a frame), and the error is that
/// times the interpolated signal's slope, which scales with the input.
/// Measured at most 1.7e-11·peak on short delays and 3.4e-10·peak with the
/// frame count past 10⁶ and a delay of 959 940 frames (review of M2.10-4).
const DELAY_FRACTIONAL_TOLERANCE: f64 = 1e-9;

/// `lib.delay_core` against `std.delay`: bit-exact at whole-frame delays from
/// frame 0 (an impulse at frame 0 included), within 1e-9 at fractional and
/// audio-rate modulated delays.
#[test]
fn delay_core_is_bit_exact_at_whole_frame_delays() {
    for c in delay_cases() {
        run(&c);
    }
}

/// The delay's comparisons (the long delay and the documented difference
/// between 1 and 2 frames have tests of their own, below).
pub(super) fn delay_cases() -> Vec<Case> {
    let o = ("out", "out");
    let i = vec![("sig.out", "in", 1.0)];
    let fractional = Tolerance::Relative(DELAY_FRACTIONAL_TOLERANCE);
    let mut cases = vec![
        // 250 ms and 10 ms are whole frames at 48 and 96 kHz.
        case(
            "delay_core",
            "noise, 250 ms",
            "time_ms = 250",
            noise(),
            i.clone(),
            o,
            Tolerance::Exact,
        ),
        case(
            "delay_core",
            "impulses, 10 ms",
            "time_ms = 10",
            impulses(1000),
            i.clone(),
            o,
            Tolerance::Exact,
        ),
        case(
            "delay_core",
            "saw sweep, 5 ms",
            "time_ms = 5",
            saw_sweep(0.5),
            i.clone(),
            o,
            Tolerance::Exact,
        ),
        case(
            "delay_core",
            "time steps 100/250 ms",
            "time_ms = 100",
            noise() + &square(5.0),
            vec![("sig.out", "in", 1.0), ("step.out", "time_ms", 150.0)],
            o,
            Tolerance::Exact,
        ),
        case(
            "delay_core",
            "noise, 10.01 ms",
            "time_ms = 10.01",
            noise(),
            i.clone(),
            o,
            fractional,
        ),
        case(
            "delay_core",
            "audio-rate time",
            "time_ms = 5",
            noise() + &audio_rate(),
            vec![("sig.out", "in", 1.0), ("wobble.out", "time_ms", 1.0)],
            o,
            fractional,
        ),
        // A large input: the error scales with it (noise at ±100).
        case(
            "delay_core",
            "noise at ±100, 10.01 ms",
            "time_ms = 10.01",
            noise(),
            vec![("sig.out", "in", 200.0)],
            o,
            fractional,
        ),
    ];
    for c in &mut cases {
        c.seconds = 0.5;
    }
    cases
}

/// The fractional delay at its longest and with the frame count past 10⁶
/// (where `std.frames`' `lo` and the buffer's positions wrap): 9999.37 ms
/// at 96 kHz, 959 939.52 frames, noise at ±1, 1 050 000 frames, within
/// 1e-9 of the input's peak.
#[test]
fn delay_core_long_fractional_delay_past_a_million_frames() {
    let mut c = case(
        "delay_core",
        "noise at ±1, 9999.37 ms, past 10⁶ frames",
        "time_ms = 9999.37",
        noise(),
        vec![("sig.out", "in", 2.0)],
        ("out", "out"),
        Tolerance::Relative(DELAY_FRACTIONAL_TOLERANCE),
    );
    c.seconds = 1_050_000.0 / 96_000.0;
    run_at(&c, 96_000);
}

/// The documented difference for delays between 1 and 2 frames: the native
/// replaces its newest Hermite point by the frame before (a causal
/// fallback); the composite reads the current input. Measured, and bounded
/// by the size of the input (noise at ±0.5).
#[test]
fn delay_core_differs_between_one_and_two_frames_as_documented() {
    for rate in RATES {
        // 1.5 frames.
        let ms = 1.5 * 1000.0 / f64::from(rate);
        let c = case(
            "delay_core",
            "noise, 1.5 frames",
            &format!("time_ms = {ms:?}"),
            noise(),
            vec![("sig.out", "in", 1.0)],
            ("out", "out"),
            Tolerance::Abs(1.0),
        );
        let frames = (0.25 * f64::from(rate)) as u64;
        let rendered = render(&project(&c, rate, "ref.out", "x.out"), frames, 64, 1);
        assert_eq!(faults(&rendered), Vec::<String>::new());
        let (native, composite) = channels(&rendered);
        let e = errors(&native, &composite);
        println!(
            "VALIDATION delay_core / noise, 1.5 frames (documented difference) / {rate} Hz / out: max {:.3e}, rms {:.3e}, bit-exact {}, {} of {} frames differ",
            e.max,
            e.rms,
            e.differing == 0,
            e.differing,
            native.len()
        );
        assert!(e.max <= 1.0 && e.differing > 0);
    }
}

/// `lib.tanh_shaper_core` against `std.tanh_shaper` at low drive: per frame
/// within 1e-9 + 0.035·Δu² (the midpoint rule's curvature term,
/// [`MIDPOINT_CURVATURE`]). Only low drive is a meaningful comparison: the
/// error grows with Δu², so at drive 5 or 20 on noise it is of the order of
/// the output itself (a review probe measured 0.24 and 0.73).
#[test]
fn tanh_shaper_core_is_within_the_midpoint_bound() {
    for c in shaper_cases() {
        run(&c);
    }
}

/// The shaper's comparisons, at low drive.
pub(super) fn shaper_cases() -> Vec<Case> {
    let o = ("out", "out");
    let mut cases = Vec::new();
    for drive in [0.1, 0.5, 1.0] {
        let p = format!("drive = {drive:?}");
        cases.extend([
            case(
                "tanh_shaper_core",
                "noise",
                &p,
                noise(),
                vec![("sig.out", "in", 1.0)],
                o,
                Tolerance::Midpoint { drive },
            ),
            case(
                "tanh_shaper_core",
                "saw sweep",
                &p,
                saw_sweep(0.25),
                vec![("sig.out", "in", 1.0)],
                o,
                Tolerance::Midpoint { drive },
            ),
            case(
                "tanh_shaper_core",
                "impulses",
                &p,
                impulses(500),
                vec![("sig.out", "in", 1.0)],
                o,
                Tolerance::Midpoint { drive },
            ),
            case(
                "tanh_shaper_core",
                "1 kHz sine",
                &p,
                audio_rate(),
                vec![("wobble.out", "in", 1.0)],
                o,
                Tolerance::Midpoint { drive },
            ),
        ]);
    }
    // Drive steps between 0.1 and 1: the midpoint bound at its largest,
    // |Δu| ≤ 1 (drive at most 1, noise at ±0.5), so 0.035 + 1e-9.
    cases.push(case(
        "tanh_shaper_core",
        "drive steps",
        "drive = 0.1",
        noise() + &square(20.0),
        vec![("sig.out", "in", 1.0), ("step.out", "drive", 0.9)],
        o,
        Tolerance::Abs(MIDPOINT_CURVATURE + 1e-9),
    ));
    cases
}
