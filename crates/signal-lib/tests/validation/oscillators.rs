//! The oscillators against their natives.

use super::common::faults;
use super::{
    Case, RATES, Tolerance, audio_rate, case, channels, errors, impulses, noise, project, render,
    run, square,
};

/// `lib.osc_core` against `std.osc` at shape 0 (sine): bit-exact, at fixed
/// and swept frequency, with impulses, noise and audio-rate phase
/// modulation, and frequency steps.
#[test]
fn osc_core_sine_is_bit_exact_with_std_osc() {
    for c in osc_cases() {
        run(&c);
    }
}

/// The oscillator's comparisons (its sine against `std.osc` at shape 0).
pub(super) fn osc_cases() -> Vec<Case> {
    let o = ("out", "out");
    let mut cases = vec![
        case(
            "osc_core",
            "fixed 440 Hz",
            "freq = 440",
            String::new(),
            vec![],
            o,
            Tolerance::Exact,
        ),
        case(
            "osc_core",
            "noise pm",
            "freq = 330",
            noise(),
            vec![("sig.out", "pm", 0.2)],
            o,
            Tolerance::Exact,
        ),
        case(
            "osc_core",
            "saw sweep freq",
            "freq = 0",
            "glide = { module = \"std.phasor\", freq = 4 }\n".to_owned(),
            vec![("glide.phase", "freq", 15_000.0)],
            o,
            Tolerance::Exact,
        ),
        case(
            "osc_core",
            "impulses pm",
            "freq = 1000",
            impulses(700),
            vec![("sig.out", "pm", 0.25)],
            o,
            Tolerance::Exact,
        ),
        case(
            "osc_core",
            "freq steps",
            "freq = 220",
            square(10.0),
            vec![("step.out", "freq", 660.0)],
            o,
            Tolerance::Exact,
        ),
        case(
            "osc_core",
            "audio-rate pm",
            "freq = 220",
            audio_rate(),
            vec![("wobble.out", "pm", 0.3)],
            o,
            Tolerance::Exact,
        ),
    ];
    for c in &mut cases {
        c.native_only = "shape = 0";
    }
    cases
}

/// The expected difference of the naive saw: without polyBLEP, `saw`
/// differs from `std.osc` at shape 1 only on frames whose phase is within
/// one step Δ of the wrap, by the residual (at most 1), and equals it
/// elsewhere bit for bit.
#[test]
fn osc_core_saw_differs_from_std_osc_only_by_the_polyblep_residual() {
    for rate in RATES {
        for freq in [440.0, 2003.0] {
            let mut c = case(
                "osc_core",
                "saw against shape 1",
                &format!("freq = {freq:?}"),
                String::new(),
                vec![],
                ("out", "saw"),
                Tolerance::Abs(1.0),
            );
            c.native_only = "shape = 1";
            let frames = (0.25 * f64::from(rate)) as u64;
            let rendered = render(&project(&c, rate, "ref.out", "x.saw"), frames, 64, 1);
            assert_eq!(faults(&rendered), Vec::<String>::new());
            let (native, composite) = channels(&rendered);
            let e = errors(&native, &composite);
            println!(
                "VALIDATION osc_core / saw {freq} Hz against shape 1 / {rate} Hz / saw: max {:.3e}, rms {:.3e}, bit-exact {}, {} of {} frames differ",
                e.max,
                e.rms,
                e.differing == 0,
                e.differing,
                native.len()
            );
            let dt = freq / f64::from(rate);
            let mut phase = 0.0f64;
            for (n, (a, b)) in native.iter().zip(&composite).enumerate() {
                let near_wrap = phase < dt || phase > 1.0 - dt;
                if near_wrap {
                    assert!((a - b).abs() <= 1.0 + 1e-12, "frame {n}: {a} vs {b}");
                } else {
                    assert_eq!(a.to_bits(), b.to_bits(), "frame {n}: {a} vs {b}");
                }
                let next = phase + dt;
                phase = next - next.floor();
            }
            assert!(e.differing > 0);
        }
    }
}
