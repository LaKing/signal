//! The physical models stay finite when their parameters jump between range
//! limits on every frame (finding auditor-1-modal-modulation-overflow): a
//! unit impulse on every signal input and a trigger on every event input on
//! frame 0, then silence, with the named parameters alternating between two
//! values each frame and the others fixed or at their defaults. Run through
//! the contract's `finite_output` check at every rate, in calls of 1 frame.

use signal_contract::{Case, Check, Stimulus};
use signal_core::{EventPayload, ModuleDescriptor};

/// `alternating`: (name, even-frame value, odd-frame value); `fixed`:
/// (name, value); every vector input row alternates between `rows.0`
/// and `rows.1`.
fn stimulus(
    descriptor: &ModuleDescriptor,
    frames: usize,
    alternating: &[(&str, f64, f64)],
    fixed: &[(&str, f64)],
    rows: (f64, f64),
) -> Stimulus {
    let ports = descriptor.ports.iter();
    let inputs = ports.filter(|p| p.direction == signal_core::Direction::In);
    let mut signals = Vec::new();
    let mut events = Vec::new();
    for port in inputs {
        match port.shape {
            signal_core::PortShape::Signal => {
                let mut x = vec![0.0; frames];
                x[0] = 1.0;
                signals.push(x);
            }
            signal_core::PortShape::Events => events.push(vec![(0, EventPayload::Trigger)]),
            signal_core::PortShape::Vector(width) => {
                let row: Vec<f64> = (0..frames)
                    .map(|n| if n % 2 == 0 { rows.0 } else { rows.1 })
                    .collect();
                signals.extend((0..width).map(|_| row.clone()));
            }
            _ => {}
        }
    }
    let parameters = descriptor
        .parameters
        .iter()
        .map(|p| {
            if let Some(&(_, a, b)) = alternating.iter().find(|(n, ..)| *n == p.name) {
                (0..frames)
                    .map(|n| if n % 2 == 0 { a } else { b })
                    .collect()
            } else {
                let value = fixed.iter().find(|(n, _)| *n == p.name).map(|&(_, v)| v);
                vec![value.unwrap_or(p.default); frames]
            }
        })
        .collect();
    Stimulus {
        signals,
        parameters,
        events,
    }
}

fn range(descriptor: &ModuleDescriptor, name: &str) -> (f64, f64) {
    let p = descriptor
        .parameters
        .iter()
        .find(|p| p.name == name)
        .unwrap();
    (p.range.min, p.range.max)
}

/// The auditor's stimulus: freq alternating 100 and 21 000 Hz, one string
/// mode, decay_s 60, law 0, position ½.
fn modal(descriptor: &ModuleDescriptor, _seed: u64, frames: usize) -> Stimulus {
    let fixed = [
        ("material", 0.0),
        ("modes", 1.0),
        ("decay_s", 60.0),
        ("law", 0.0),
        ("position", 0.5),
    ];
    stimulus(
        descriptor,
        frames,
        &[("freq", 100.0, 21_000.0)],
        &fixed,
        (0.0, 0.0),
    )
}

/// M2.10-8: every continuous parameter of the bank but the decay and
/// its tilt between its range limits, and every vector row between 15 and 0
/// (factors 16 and 1); 64 modes, decay 60 s and law 0 so the excitation
/// keeps ringing (`modal_decay` moves those). `gain` is at its maximum on
/// the even frames: on the odd ones `freq` 21 kHz times `mode_freq`'s 16
/// puts every mode above Nyquist, where the bank's Nyquist fade makes it
/// silent, so the loud frames are the low ones and the bank is heard.
fn modal_all(descriptor: &ModuleDescriptor, _seed: u64, frames: usize) -> Stimulus {
    let alternating: Vec<(&str, f64, f64)> = descriptor
        .parameters
        .iter()
        .filter(|p| !["modes", "decay_s", "law", "damping_tilt"].contains(&p.name))
        .map(|p| match p.name {
            "freq" => ("freq", 100.0, 21_000.0),
            "gain" => ("gain", p.range.max, p.range.min),
            _ => (p.name, p.range.min, p.range.max),
        })
        .collect();
    let fixed = [("modes", 64.0), ("decay_s", 60.0), ("law", 0.0)];
    stimulus(descriptor, frames, &alternating, &fixed, (15.0, 0.0))
}

/// The decay between its limits: `decay_s` 60 and 0.01, `law` 0 and 3,
/// `damping_tilt` 0 and 10,
/// every vector row 63 and −1 (factors 64 and 0, `mode_decay` 64 and
/// 1/64). The excitation dies out (checked for finiteness only).
fn modal_decay(descriptor: &ModuleDescriptor, _seed: u64, frames: usize) -> Stimulus {
    let alternating = [
        ("decay_s", 60.0, 0.01),
        ("law", 0.0, 3.0),
        ("damping_tilt", 0.0, 10.0),
        ("freq", 100.0, 21_000.0),
    ];
    stimulus(
        descriptor,
        frames,
        &alternating,
        &[("modes", 64.0)],
        (63.0, -1.0),
    )
}

/// The same at the largest gain the parameters allow: decay 60 s, law 0,
/// gain 4, rows between 15 and 63 (factors 16 and 64), with only the
/// frequency, material and pickup moving.
fn modal_loud(descriptor: &ModuleDescriptor, _seed: u64, frames: usize) -> Stimulus {
    let alternating = [
        ("freq", 100.0, 21_000.0),
        ("material", 0.0, 5.0),
        ("pickup", 0.01, 0.99),
        ("brightness", -1.0, 1.0),
    ];
    let fixed = [
        ("modes", 64.0),
        ("decay_s", 60.0),
        ("law", 0.0),
        ("gain", 4.0),
        ("pickup_mix", 1.0),
    ];
    stimulus(descriptor, frames, &alternating, &fixed, (15.0, 63.0))
}

/// M2.10-8: the exciter's level, hardness and added parameters between
/// their range limits and its duration between 5 and 50 ms on every
/// frame (a length change rebases the excitation every frame), as a bow
/// and as a noise burst.
fn exciter_with(descriptor: &ModuleDescriptor, frames: usize, kind: f64) -> Stimulus {
    let alternating: Vec<(&str, f64, f64)> = descriptor
        .parameters
        .iter()
        .filter(|p| p.name != "kind")
        .map(|p| match p.name {
            "duration_ms" => ("duration_ms", 5.0, 50.0),
            "level" => ("level", 1.0, 0.2),
            _ => (p.name, p.range.min, p.range.max),
        })
        .collect();
    stimulus(
        descriptor,
        frames,
        &alternating,
        &[("kind", kind)],
        (0.0, 0.0),
    )
}

fn exciter_bow(descriptor: &ModuleDescriptor, _seed: u64, frames: usize) -> Stimulus {
    exciter_with(descriptor, frames, 3.0)
}

fn exciter_noise(descriptor: &ModuleDescriptor, _seed: u64, frames: usize) -> Stimulus {
    exciter_with(descriptor, frames, 2.0)
}

/// freq, brightness and stiffness between their range limits, decay_s 60.
fn string(descriptor: &ModuleDescriptor, _seed: u64, frames: usize) -> Stimulus {
    let (lo, hi) = range(descriptor, "freq");
    let alternating = [
        ("freq", lo, hi),
        ("brightness", 0.0, 1.0),
        ("stiffness", 1.0, 0.0),
    ];
    stimulus(
        descriptor,
        frames,
        &alternating,
        &[("decay_s", 60.0)],
        (0.0, 0.0),
    )
}

/// The same as [`string`] with only the frequency moving, between 20 Hz
/// and 20 000 Hz, at full stiffness.
fn string_freq(descriptor: &ModuleDescriptor, _seed: u64, frames: usize) -> Stimulus {
    let fixed = [("decay_s", 60.0), ("stiffness", 1.0), ("brightness", 1.0)];
    stimulus(
        descriptor,
        frames,
        &[("freq", 20.0, 20_000.0)],
        &fixed,
        (0.0, 0.0),
    )
}

/// The auditor's stimulus (finding auditor-1-mass-spring-modulation-
/// overflow): spring_hz at its range maximum (clamped to sr/2π) on even
/// frames and 0 on odd ones, so the frame-0 impulse drives a stiff chain;
/// 32 masses, decay_s 60, fixed–fixed, default drive and pickup nodes.
fn mass_spring(descriptor: &ModuleDescriptor, _seed: u64, frames: usize) -> Stimulus {
    let (lo, hi) = range(descriptor, "spring_hz");
    let fixed = [("masses", 32.0), ("decay_s", 60.0), ("boundary", 0.0)];
    stimulus(
        descriptor,
        frames,
        &[("spring_hz", hi, lo)],
        &fixed,
        (0.0, 0.0),
    )
}

/// The same with the boundary alternating too, heard at the free end.
fn mass_spring_boundary(descriptor: &ModuleDescriptor, _seed: u64, frames: usize) -> Stimulus {
    let (lo, hi) = range(descriptor, "spring_hz");
    let alternating = [("spring_hz", hi, lo), ("boundary", 0.0, 1.0)];
    let fixed = [("masses", 32.0), ("decay_s", 60.0), ("pickup_node", 32.0)];
    stimulus(descriptor, frames, &alternating, &fixed, (0.0, 0.0))
}

fn finite(name: &str, stimulus: signal_contract::StimulusFn) {
    let case = Case {
        seed: 0,
        blocks: vec![1],
    };
    if let Err(failure) = Check::FiniteOutput.run_case(&super::std_type(name), stimulus, &case) {
        panic!("{failure}");
    }
}

/// Renders 4096 frames of `stimulus` at 44.1 kHz one frame at a time and
/// asserts that the model is excited while it is modulated: the output
/// moves on frames after the impulse, so the probe cannot pass on silence.
fn excited(name: &str, stimulus: signal_contract::StimulusFn) {
    use signal_core::{Event, Inputs, Outputs, PrepareContext, Primitive, RngStream};
    let module_type = super::std_type(name);
    let frames = 4096;
    let input = stimulus(&module_type.descriptor, 0, frames);
    let Primitive::Direct(mut primitive) = (module_type.create)() else {
        panic!("{name} is direct");
    };
    primitive.prepare(&PrepareContext {
        sample_rate: 44_100.0,
        max_frames: 1,
        rng: RngStream::derive(0, &"/probe".parse().unwrap()),
        lent: None,
        generation: 0,
    });
    let mut moving = 0;
    let mut last = 0.0;
    for n in 0..frames {
        let signals: Vec<f64> = input.signals.iter().map(|s| s[n]).collect();
        let parameters: Vec<f64> = input.parameters.iter().map(|p| p[n]).collect();
        let mut events = Vec::new();
        let mut ends = Vec::new();
        for port in &input.events {
            for &(frame, payload) in port {
                if frame == n as u64 {
                    events.push(Event { offset: 0, payload });
                }
            }
            ends.push(events.len());
        }
        let mut out = [f64::NAN];
        primitive.process(
            &Inputs::new(1, &signals, &parameters, &events, &ends),
            &mut Outputs::new(1, &mut out, &mut []),
        );
        if n > 0 && out[0] != last {
            moving += 1;
        }
        last = out[0];
    }
    println!(
        "{name}: the output moves on {moving} of {} frames",
        frames - 1
    );
    assert!(
        moving > frames / 2,
        "{name} is not excited: {moving} moving frames"
    );
}

#[test]
fn modal_stays_finite_when_freq_alternates_every_frame() {
    excited("std.modal", modal);
    finite("std.modal", modal);
}

/// M2.10-8 (AC6, AC10): every parameter and vector row of the bank.
#[test]
fn modal_stays_finite_when_every_parameter_alternates_every_frame() {
    for stimulus in [modal_all, modal_loud] {
        excited("std.modal", stimulus);
        finite("std.modal", stimulus);
    }
    finite("std.modal", modal_decay);
}

/// M2.10-8 (AC7): the exciter under every parameter at once.
#[test]
fn exciter_stays_finite_when_its_parameters_alternate_every_frame() {
    for stimulus in [exciter_bow, exciter_noise] {
        finite("std.exciter", stimulus);
    }
}

#[test]
fn string_stays_finite_when_its_parameters_alternate_every_frame() {
    for stimulus in [string, string_freq] {
        excited("std.string", stimulus);
        finite("std.string", stimulus);
    }
}

#[test]
fn mass_spring_stays_finite_when_its_spring_alternates_every_frame() {
    for stimulus in [mass_spring, mass_spring_boundary] {
        excited("std.mass_spring", stimulus);
        finite("std.mass_spring", stimulus);
    }
}
