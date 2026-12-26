//! Where the core versions end: long times, high rates, large inputs.

use super::common::faults;
use super::{
    ADSR_TOLERANCE, RATES, Tolerance, assert_bounded, case, channels, errors, first_frame, noise,
    project, render,
};

/// Range difference: above 99 999 Hz the delay holds at most 999 990 frames
/// (positions are signals, the frame count wraps at 10⁶). At 192 kHz and
/// 6000 ms an impulse at frame 0 comes out after exactly 999 990 frames,
/// where `std.delay` holds it for 1 152 000.
#[test]
fn delay_core_holds_at_most_999_990_frames_above_99_999_hz() {
    let c = case(
        "delay_core",
        "impulse, 6000 ms",
        "time_ms = 6000",
        first_frame(),
        vec![("sig.out", "in", 1.0)],
        ("out", "out"),
        Tolerance::Exact,
    );
    let rendered = render(&project(&c, 192_000, "ref.out", "x.out"), 999_992, 256, 1);
    assert_eq!(faults(&rendered), Vec::<String>::new());
    assert_bounded(&rendered, "delay at 192 kHz");
    let (native, composite) = channels(&rendered);
    assert!(native.iter().all(|s| *s == 0.0));
    for (n, s) in composite.iter().enumerate() {
        let expected = if n == 999_990 { 1.0 } else { 0.0 };
        assert_eq!(*s, expected, "frame {n}");
    }
}

/// The attack length rounds as the native's, ⌊(attack·sr)/1000 + ½⌋, at the
/// rounding boundaries too (review of M2.10-4, auditor-1): attacks whose
/// frame count is a half-integer, and one ulp either side, at both rates,
/// and the reviewer's 0.6770833333333333 ms at 48 kHz (32 frames natively;
/// an attack computed as attack·(sr/1000) gave 33 and an error of 0.03).
/// A sustained gate, through the attack and into the decay, within 1e-9.
#[test]
fn adsr_core_attack_length_rounds_as_the_native() {
    let o = ("out", "out");
    for rate in RATES {
        let mut attacks = vec![0.6770833333333333];
        for frames in [0.5, 1.5, 31.5, 32.5, 100.5, 1000.5] {
            let ms = frames * 1000.0 / f64::from(rate);
            attacks.extend([
                f64::from_bits(ms.to_bits() - 1),
                ms,
                f64::from_bits(ms.to_bits() + 1),
            ]);
        }
        for attack in attacks {
            let c = case(
                "adsr_core",
                "attack rounding",
                &format!("attack_ms = {attack:?}, decay_ms = 1, sustain = 0.5"),
                "on = { module = \"std.const\", value = 1 }\n".to_owned(),
                vec![("on.out", "gate", 1.0)],
                o,
                Tolerance::Abs(ADSR_TOLERANCE),
            );
            let frames = (attack * f64::from(rate) / 1000.0) as u64 + 200;
            let rendered = render(&project(&c, rate, "ref.out", "x.out"), frames, 64, 1);
            assert_eq!(faults(&rendered), Vec::<String>::new(), "{attack} ms");
            let (native, composite) = channels(&rendered);
            let e = errors(&native, &composite);
            println!(
                "VALIDATION adsr_core / attack {attack:?} ms / {rate} Hz / out: max {:.3e}, rms {:.3e}, bit-exact {}, {} of {} frames differ",
                e.max,
                e.rms,
                e.differing == 0,
                e.differing,
                native.len()
            );
            assert!(
                e.max <= ADSR_TOLERANCE,
                "attack {attack} ms at {rate} Hz: {}",
                e.max
            );
        }
    }
}

/// Range difference: the attack is at most 999 999 frames. At 192 kHz an
/// attack of 6000 ms (1 152 000 frames natively) rises as i/999 999.
#[test]
fn adsr_core_attack_is_at_most_999_999_frames() {
    let c = case(
        "adsr_core",
        "gate on, attack 6000 ms",
        "attack_ms = 6000",
        "on = { module = \"std.const\", value = 1 }\n".to_owned(),
        vec![("on.out", "gate", 1.0)],
        ("out", "out"),
        Tolerance::Exact,
    );
    let rendered = render(&project(&c, 192_000, "ref.out", "x.out"), 2000, 64, 1);
    assert_eq!(faults(&rendered), Vec::<String>::new());
    let (native, composite) = channels(&rendered);
    for i in 0..2000 {
        assert_eq!(native[i], i as f64 / 1_152_000.0, "native, frame {i}");
        assert_eq!(composite[i], i as f64 / 999_999.0, "composite, frame {i}");
    }
}

/// ADR 0043: the filters' cutoff ends at 100 kHz, the native's range and the
/// composites' cap (before, 318 309 Hz, which acted only above 649 610 Hz),
/// so π·fc stays within ±1e6. At 999 999 Hz with the cutoff at its maximum
/// neither faults, and the pair is bit-exact: no range difference is left.
#[test]
fn the_filters_cutoff_ends_where_the_native_s_does() {
    for (pair, outputs) in [
        ("svf_core", &["lp", "bp", "hp"][..]),
        ("onepole_core", &["lp", "hp"][..]),
    ] {
        for &output in outputs {
            let c = case(
                pair,
                "noise, cutoff 1e5",
                "cutoff_hz = 100000",
                noise(),
                vec![("sig.out", "in", 1.0)],
                (output, output),
                Tolerance::Abs(2.0),
            );
            let rendered = render(
                &project(
                    &c,
                    999_999,
                    &format!("ref.{output}"),
                    &format!("x.{output}"),
                ),
                4800,
                64,
                1,
            );
            assert_eq!(faults(&rendered), Vec::<String>::new(), "{pair}");
            assert_bounded(&rendered, pair);
            let (native, composite) = channels(&rendered);
            let e = errors(&native, &composite);
            println!(
                "VALIDATION {pair} / noise, cutoff at its maximum (100 000 Hz, below 0.49·sr = 489 999.5 Hz) / 999999 Hz / {output}: max {:.3e}, rms {:.3e}, bit-exact {}, {} of {} frames differ",
                e.max,
                e.rms,
                e.differing == 0,
                e.differing,
                native.len()
            );
            assert_eq!(e.differing, 0, "{pair} / {output}: bit-exact");
        }
    }
}

/// The sample-rate domain: above 999 999 Hz `std.sample_rate`'s own output
/// exceeds ±1e6, so the composites that read the rate fault there (a
/// magnitude fault, muted) and every sample stays within ±1e6.
#[test]
fn above_999_999_hz_the_rate_faults_and_samples_stay_bounded() {
    for pair in signal_lib::VALIDATION
        .iter()
        .filter(|p| p.composite != "tanh_shaper_core")
    {
        let port = pair.outputs[0];
        let input = match pair.composite {
            "adsr_core" => "gate",
            "osc_core" => "pm",
            _ => "in",
        };
        let c = case(
            pair.composite,
            "noise",
            "",
            noise(),
            vec![("sig.out", input, 1.0)],
            (port, port),
            Tolerance::Exact,
        );
        let rendered = render(
            &project(&c, 1_000_001, &format!("ref.{port}"), &format!("x.{port}")),
            256,
            64,
            1,
        );
        let faults = faults(&rendered);
        assert!(
            faults
                .iter()
                .any(|f| f.contains("\"magnitude\"") && f.contains("rate")),
            "{}: {faults:?}",
            pair.composite
        );
        assert_bounded(&rendered, pair.composite);
    }
}

/// The input amplitude each composite takes without a fault, on noise
/// scaled by 1, 10², 10⁴ and 10⁶ at its defaults: reported, and every sample
/// stays within ±1e6 with only magnitude faults. Where neither side faults,
/// the outputs are also compared (review of M2.10-4): the bit-exact pairs
/// stay bit-exact (the delay at its default 250 ms, whole frames), the lag
/// within 1e-9 of the input's size and the envelope within 1e-9; the
/// shaper's error is only printed, its drive·in being far beyond low drive.
/// Several composites' intermediates go through the core types that clamp
/// silently to ±1e6 (`std.sub`, `std.div`, `std.tan`, `std.exp`,
/// `std.scale`, `std.clamp`) as well as `std.add` and `std.mul`, which fault,
/// so near the bound a composite could clamp without a fault; the
/// comparison is what would show it.
#[test]
fn input_amplitude_headroom_is_reported_and_bounded() {
    for pair in &signal_lib::VALIDATION {
        let port = pair.outputs[0];
        let input = match pair.composite {
            "adsr_core" => "gate",
            "osc_core" => "pm",
            _ => "in",
        };
        let mut headroom = 0.0;
        for scale in [1.0, 1e2, 1e4, 1e6] {
            let mut c = case(
                pair.composite,
                "noise",
                "",
                noise(),
                vec![("sig.out", input, 2.0 * scale)],
                (port, port),
                Tolerance::Exact,
            );
            if pair.composite == "osc_core" {
                c.native_only = "shape = 0";
            }
            let rendered = render(
                &project(&c, 48_000, &format!("ref.{port}"), &format!("x.{port}")),
                4800,
                64,
                1,
            );
            assert_bounded(&rendered, pair.composite);
            let faults = faults(&rendered);
            assert!(
                faults
                    .iter()
                    .all(|f| f.contains("\"magnitude\"") || f.contains("\"mute\"")),
                "{}: {faults:?}",
                pair.composite
            );
            let composite_faulted = faults.iter().any(|f| f.contains("\"address\":\"/x/"));
            if !composite_faulted {
                headroom = scale;
            }
            if faults.is_empty() {
                let (native, composite) = channels(&rendered);
                let e = errors(&native, &composite);
                println!(
                    "HEADROOM lib.{} at input amplitude {scale:e}: no fault, max error {:.3e}, bit-exact {}",
                    pair.composite,
                    e.max,
                    e.differing == 0
                );
                match pair.composite {
                    "tanh_shaper_core" => {}
                    "lag_core" => assert!(e.max <= 1e-9 * scale, "lag at {scale}: {}", e.max),
                    "adsr_core" => assert!(e.max <= 1e-9, "adsr at {scale}: {}", e.max),
                    other => assert_eq!(e.differing, 0, "{other} at {scale}: not bit-exact"),
                }
            }
        }
        println!(
            "HEADROOM lib.{}: no fault up to input amplitude {headroom:e}",
            pair.composite
        );
    }
}
