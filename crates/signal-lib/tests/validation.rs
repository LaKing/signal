//! M2.10-4 (ADR 0027 §4, "Validation"): every library composite rebuilt from
//! core primitives (`signal_lib::VALIDATION`) rendered against its native
//! reference on the same stimuli, at 48 and 96 kHz, through the engine.
//!
//! Each case is one project: the stimulus feeds the native `ref` and the
//! composite `x` alike; `ref`'s output goes to the sink's left channel and
//! `x`'s to its right, so both run in the same render. The suite prints, per
//! pair, stimulus, rate and output, the largest absolute error, the RMS error,
//! whether the two are bit-exact (every sample's bits equal, frame 0
//! included) and how many frames differ, and asserts the stated tolerance:
//! bit-exact, a maximum absolute error, or (the shaper) a per-frame bound.
//! The tolerances are measurements with headroom, recorded with their reasons
//! in each composite's file and in `docs/benchmarks.md` ("Validation pairs");
//! the numbers inform, they do not judge quality (AGENTS.md rule 6).
//!
//! Also here: determinism across block sizes and thread counts, the range
//! differences (the delay above 99 999 Hz, the attack at 192 kHz, the filters'
//! cutoff cap at 999 999 Hz), the sample-rate domain (std.sample_rate faults
//! above 999 999 Hz) and the input amplitude each composite takes without a
//! fault. Every render asserts every sample within ±1e6 (AC10).

mod common;

use common::{faults, registry};
use signal_engine::{Engine, EngineConfig};
use signal_output::{Render, render_blocks};
use signal_project::{Project, SourceFile};

#[path = "validation/delays.rs"]
mod delays;
#[path = "validation/limits.rs"]
mod limits;
#[path = "validation/oscillators.rs"]
mod oscillators;

use delays::{delay_cases, shaper_cases};
use oscillators::osc_cases;

/// What a case asserts.
#[derive(Clone, Copy, Debug)]
enum Tolerance {
    /// Every sample's bits equal.
    Exact,
    /// The largest absolute error at most this.
    Abs(f64),
    /// The largest absolute error at most this times the input's largest
    /// magnitude over the render (the case's first input, from a second
    /// render): for an error that scales with the signal, as an
    /// interpolation position's rounding does.
    Relative(f64),
    /// `std.tanh_shaper` against the midpoint form: per frame at most
    /// 1e-9 + [`MIDPOINT_CURVATURE`]·Δu², u = drive·in, from the case's
    /// input (a second render).
    Midpoint { drive: f64 },
}

/// One comparison: `x` (the composite) against `ref` (the native type) on
/// the stimulus `stimulus`, compared at `output`.
struct Case {
    pair: &'static str,
    stimulus: &'static str,
    /// Parameters of `ref` and `x` (`key = value, …`), the same names.
    parameters: String,
    /// Parameters of `ref` only (e.g. `std.osc`'s shape).
    native_only: &'static str,
    /// The stimulus's instances; their outputs reach `ref` and `x` through
    /// `inputs`.
    instances: String,
    /// (source port, input or parameter of both, scale).
    inputs: Vec<(&'static str, &'static str, f64)>,
    /// The output of `ref` and of `x` compared.
    output: (&'static str, &'static str),
    seconds: f64,
    tolerance: Tolerance,
}

const RATES: [u32; 2] = [48_000, 96_000];

/// The midpoint rule's error bound for tanh, with a margin for rounding:
/// the mean of f over a step of size h differs from f at the step's
/// midpoint by f″(ξ)·h²/24 for some ξ in the step, and |tanh″| is at most
/// 4/(3√3) ≈ 0.770, so by at most 0.0321·Δu². (The 1e-9 beside it covers the
/// native's own rounding: its ADAA quotient for |Δu| just above 1e-6, and
/// the midpoint it takes below.)
const MIDPOINT_CURVATURE: f64 = 0.035;

/// The stimuli, as instance lines whose output is `sig.out`, for `rate`.
fn noise() -> String {
    "noise = { module = \"std.noise\" }\nsig = { module = \"std.scale\", mul = 0.5 }\n".to_owned()
}

/// A band-limited saw at half level whose frequency rises from 50 Hz to
/// 19.2 kHz (0.4·48 kHz) over `seconds`, at both rates.
fn saw_sweep(seconds: f64) -> String {
    let top = 19_200.0 - 50.0;
    format!(
        "sweep = {{ module = \"std.phasor\", freq = {:?} }}\n\
         hz = {{ module = \"std.scale\", mul = {top:?}, add = 50 }}\n\
         saw = {{ module = \"std.osc\", shape = 1, freq = 0 }}\n\
         sig = {{ module = \"std.scale\", mul = 0.5 }}\n",
        1.0 / seconds
    )
}

/// Unit impulses at frame 0 and every `period` frames.
fn impulses(period: u32) -> String {
    format!(
        "count = {{ module = \"std.frames\" }}\n\
         period = {{ module = \"std.const\", value = {period} }}\n\
         phase = {{ module = \"std.mod\" }}\n\
         sig = {{ module = \"std.compare\", mode = 2 }}\n"
    )
}

/// One unit impulse, at frame 0.
fn first_frame() -> String {
    "first_count = { module = \"std.frames\" }\nsig = { module = \"std.compare\", mode = 2 }\n"
        .to_owned()
}

/// A gate, 1 for the first half of each of `hz`'s periods, as `step.out`.
fn square(hz: f64) -> String {
    format!(
        "step_clock = {{ module = \"std.phasor\", freq = {hz:?} }}\n\
         half = {{ module = \"std.const\", value = 0.5 }}\n\
         step = {{ module = \"std.compare\", mode = 0 }}\n"
    )
}

/// A 1 kHz sine, as `wobble.out`.
fn audio_rate() -> String {
    "wobble = { module = \"std.sine_osc\", freq = 1000 }\n".to_owned()
}

/// The internal wiring of the stimuli named in `instances`.
fn stimulus_wiring(instances: &str) -> String {
    let mut lines = String::new();
    if instances.contains("noise =") {
        lines.push_str("{ from = \"noise.out\", to = \"sig.in\" },\n");
    }
    if instances.contains("sweep =") {
        lines.push_str(
            "{ from = \"sweep.phase\", to = \"hz.in\" },\n\
             { from = \"hz.out\", to = \"saw.freq\" },\n\
             { from = \"saw.out\", to = \"sig.in\" },\n",
        );
    }
    if instances.contains("period =") {
        lines.push_str(
            "{ from = \"count.lo\", to = \"phase.a\" },\n\
             { from = \"period.out\", to = \"phase.b\" },\n\
             { from = \"phase.out\", to = \"sig.a\" },\n",
        );
    }
    if instances.contains("first_count =") {
        lines.push_str("{ from = \"first_count.lo\", to = \"sig.a\" },\n");
    }
    if instances.contains("clock = { module = \"std.phasor\", freq = 7 }") {
        lines.push_str(
            "{ from = \"clock.wrap\", to = \"ref.trigger\" },\n\
             { from = \"clock.wrap\", to = \"x.trigger\" },\n",
        );
    }
    if instances.contains("step_clock =") {
        lines.push_str(
            "{ from = \"step_clock.phase\", to = \"step.a\" },\n\
             { from = \"half.out\", to = \"step.b\" },\n",
        );
    }
    lines
}

/// The project of `case` at `rate`, with `left` and `right` to the sink.
fn project(case: &Case, rate: u32, left: &str, right: &str) -> Project {
    let comma = |p: &str| {
        if p.is_empty() {
            String::new()
        } else {
            format!(", {p}")
        }
    };
    let mut wiring = stimulus_wiring(&case.instances);
    for (from, to, scale) in &case.inputs {
        for target in ["ref", "x"] {
            wiring.push_str(&format!(
                "{{ from = \"{from}\", to = \"{target}.{to}\", scale = {scale:?} }},\n"
            ));
        }
    }
    wiring.push_str(&format!(
        "{{ from = \"{left}\", to = \"out.l\" }},\n{{ from = \"{right}\", to = \"out.r\" }},\n"
    ));
    let native = signal_lib::VALIDATION
        .iter()
        .find(|p| p.composite == case.pair)
        .unwrap()
        .native;
    let text = format!(
        "schema_version = 1\n\n[project]\nname = \"validation\"\nsample_rate = {rate}\nseed = 1\n\n\
         [instances]\nref = {{ module = \"{native}\"{}{} }}\nx = {{ module = \"lib.{}\"{} }}\n{}\
         out = {{ module = \"std.audio_out\", gain = 1 }}\n\n[wiring]\nconnections = [\n{wiring}]\n",
        comma(&case.parameters),
        comma(case.native_only),
        case.pair,
        comma(&case.parameters),
        case.instances,
    );
    Project::from_sources(vec![SourceFile {
        path: "project.toml".to_owned(),
        text,
    }])
    .unwrap_or_else(|d| panic!("{} / {}: {d:?}", case.pair, case.stimulus))
}

/// Renders `project` for `frames` in blocks of `block` on `threads`.
fn render(project: &Project, frames: u64, block: usize, threads: usize) -> Render {
    let registry = registry();
    let plan = project
        .plan(&registry)
        .unwrap_or_else(|d| panic!("{d:?}"))
        .plan;
    let mut config = EngineConfig::new(project.sample_rate, project.seed);
    config.threads = threads;
    let mut engine = Engine::new(&plan, &registry, config, Vec::new()).unwrap();
    render_blocks(&mut engine, frames, block, |_| Ok(None)).unwrap()
}

/// The left and right channels.
fn channels(render: &Render) -> (Vec<f64>, Vec<f64>) {
    let left = render.samples.iter().step_by(2).copied().collect();
    let right = render.samples.iter().skip(1).step_by(2).copied().collect();
    (left, right)
}

/// Every sample finite and within ±1e6.
fn assert_bounded(render: &Render, what: &str) {
    for s in &render.samples {
        assert!(s.is_finite() && s.abs() <= 1e6, "{what}: sample {s}");
    }
}

/// The comparison of a native and a composite channel.
struct Errors {
    max: f64,
    rms: f64,
    differing: usize,
}

fn errors(native: &[f64], composite: &[f64]) -> Errors {
    let mut sum = 0.0;
    let mut max = 0.0f64;
    let mut differing = 0;
    for (a, b) in native.iter().zip(composite) {
        if a.to_bits() != b.to_bits() {
            differing += 1;
        }
        let e = (a - b).abs();
        max = max.max(e);
        sum += e * e;
    }
    Errors {
        max,
        rms: (sum / native.len().max(1) as f64).sqrt(),
        differing,
    }
}

/// Runs `case` at both rates: renders, reports and asserts.
fn run(case: &Case) {
    for rate in RATES {
        run_at(case, rate);
    }
}

/// Runs `case` at `rate`: renders, reports and asserts.
fn run_at(case: &Case, rate: u32) {
    let frames = (case.seconds * f64::from(rate)).round() as u64;
    let (native_port, composite_port) = case.output;
    let left = format!("ref.{native_port}");
    let right = format!("x.{composite_port}");
    let rendered = render(&project(case, rate, &left, &right), frames, 64, 1);
    let what = format!(
        "{} / {} / {} Hz / {composite_port}",
        case.pair, case.stimulus, rate
    );
    assert_eq!(faults(&rendered), Vec::<String>::new(), "{what}");
    assert_bounded(&rendered, &what);
    let (native, composite) = channels(&rendered);
    let e = errors(&native, &composite);
    println!(
        "VALIDATION {what}: max {:.3e}, rms {:.3e}, bit-exact {}, {} of {} frames differ",
        e.max,
        e.rms,
        e.differing == 0,
        e.differing,
        native.len()
    );
    match case.tolerance {
        Tolerance::Exact => assert_eq!(e.differing, 0, "{what}: not bit-exact"),
        Tolerance::Abs(bound) => assert!(e.max <= bound, "{what}: {} > {bound}", e.max),
        Tolerance::Relative(factor) => {
            let peak = input_of(case, rate, frames)
                .iter()
                .fold(0.0f64, |m, x| m.max(x.abs()));
            let bound = factor * peak;
            println!(
                "VALIDATION {what}: input peak {peak:.3e}, error/peak {:.3e}",
                e.max / peak.max(f64::MIN_POSITIVE)
            );
            assert!(e.max <= bound, "{what}: {} > {factor:e}·{peak}", e.max);
        }
        Tolerance::Midpoint { drive } => {
            let x = input_of(case, rate, frames);
            let mut previous = 0.0;
            for (n, ((a, b), x)) in native.iter().zip(&composite).zip(&x).enumerate() {
                let u = drive * x;
                let step = u - previous;
                let bound = 1e-9 + MIDPOINT_CURVATURE * step * step;
                assert!((a - b).abs() <= bound, "{what}, frame {n}: {a} vs {b}");
                previous = u;
            }
        }
    }
}

/// The input `case` feeds its pair (its first input, scale applied), as
/// rendered from the same stimulus at `rate`.
fn input_of(case: &Case, rate: u32, frames: u64) -> Vec<f64> {
    let (from, _, scale) = case.inputs[0];
    let input = render(&project(case, rate, from, from), frames, 64, 1);
    channels(&input).0.iter().map(|x| scale * x).collect()
}

fn case(
    pair: &'static str,
    stimulus: &'static str,
    parameters: &str,
    instances: String,
    inputs: Vec<(&'static str, &'static str, f64)>,
    output: (&'static str, &'static str),
    tolerance: Tolerance,
) -> Case {
    Case {
        pair,
        stimulus,
        parameters: parameters.to_owned(),
        native_only: "",
        instances,
        inputs,
        output,
        seconds: 0.25,
        tolerance,
    }
}

/// The filters: noise at a fixed cutoff, a saw sweep, impulses, steps of
/// cutoff (and q) and a cutoff modulated at audio rate, every output.
fn filter_cases(pair: &'static str, outputs: &[&'static str], q: bool) -> Vec<Case> {
    let mut cases = Vec::new();
    for &output in outputs {
        let o = (output, output);
        let resonant = if q {
            "cutoff_hz = 2000, q = 5"
        } else {
            "cutoff_hz = 2000"
        };
        let sharp = if q {
            "cutoff_hz = 5000, q = 10"
        } else {
            "cutoff_hz = 5000"
        };
        let stepped = if q {
            "cutoff_hz = 300, q = 0.7"
        } else {
            "cutoff_hz = 300"
        };
        cases.push(case(
            pair,
            "noise",
            "cutoff_hz = 1000",
            noise(),
            vec![("sig.out", "in", 1.0)],
            o,
            Tolerance::Exact,
        ));
        cases.push(case(
            pair,
            "saw sweep",
            resonant,
            saw_sweep(0.25),
            vec![("sig.out", "in", 1.0)],
            o,
            Tolerance::Exact,
        ));
        cases.push(case(
            pair,
            "impulses",
            sharp,
            impulses(1000),
            vec![("sig.out", "in", 1.0)],
            o,
            Tolerance::Exact,
        ));
        let mut steps = vec![("sig.out", "in", 1.0), ("step.out", "cutoff_hz", 2700.0)];
        if q {
            steps.push(("step.out", "q", 4.0));
        }
        cases.push(case(
            pair,
            "parameter steps",
            stepped,
            noise() + &square(20.0),
            steps,
            o,
            Tolerance::Exact,
        ));
        cases.push(case(
            pair,
            "audio-rate cutoff",
            "cutoff_hz = 2000",
            noise() + &audio_rate(),
            vec![("sig.out", "in", 1.0), ("wobble.out", "cutoff_hz", 1500.0)],
            o,
            Tolerance::Exact,
        ));
    }
    cases
}

/// `lib.svf_core` against `std.svf`: bit-exact, fixed and modulated cutoff.
#[test]
fn svf_core_is_bit_exact_with_std_svf() {
    for c in filter_cases("svf_core", &["lp", "bp", "hp"], true) {
        run(&c);
    }
}

/// `lib.onepole_core` against `std.onepole`: bit-exact.
#[test]
fn onepole_core_is_bit_exact_with_std_onepole() {
    for c in filter_cases("onepole_core", &["lp", "hp"], false) {
        run(&c);
    }
}

/// The lag's stated tolerance: the rounding order of its coefficient and a
/// flush that can fall a frame apart (lag_core.toml).
const LAG_TOLERANCE: f64 = 1e-9;

/// `lib.lag_core` against `std.lag`, within 1e-9.
#[test]
fn lag_core_is_within_its_tolerance_of_std_lag() {
    for c in lag_cases() {
        run(&c);
    }
}

/// The lag's comparisons.
fn lag_cases() -> Vec<Case> {
    let t = Tolerance::Abs(LAG_TOLERANCE);
    let o = ("out", "out");
    let i = vec![("sig.out", "in", 1.0)];
    vec![
        case(
            "lag_core",
            "noise",
            "rise_ms = 5, fall_ms = 50",
            noise(),
            i.clone(),
            o,
            t,
        ),
        case(
            "lag_core",
            "saw sweep",
            "rise_ms = 1, fall_ms = 3",
            saw_sweep(0.25),
            i.clone(),
            o,
            t,
        ),
        case(
            "lag_core",
            "impulses",
            "rise_ms = 0.5, fall_ms = 20",
            impulses(2000),
            i.clone(),
            o,
            t,
        ),
        case(
            "lag_core",
            "square input",
            "rise_ms = 10, fall_ms = 30",
            square(10.0),
            vec![("step.out", "in", 1.0)],
            o,
            t,
        ),
        case(
            "lag_core",
            "parameter steps",
            "rise_ms = 2, fall_ms = 2",
            noise() + &square(20.0),
            vec![
                ("sig.out", "in", 1.0),
                ("step.out", "rise_ms", 30.0),
                ("step.out", "fall_ms", 7.0),
            ],
            o,
            t,
        ),
        case(
            "lag_core",
            "audio-rate time",
            "rise_ms = 10, fall_ms = 10",
            noise() + &audio_rate(),
            vec![("sig.out", "in", 1.0), ("wobble.out", "rise_ms", 8.0)],
            o,
            t,
        ),
        case(
            "lag_core",
            "zero time",
            "rise_ms = 0, fall_ms = 0",
            noise(),
            i,
            o,
            t,
        ),
    ]
}

/// The envelope's stated tolerance: the flush threshold, by which a stage
/// change can fall a frame apart (adsr_core.toml).
const ADSR_TOLERANCE: f64 = 1e-9;

/// `lib.adsr_core` against `std.adsr`, within 1e-9: gates (a square, noise,
/// one-frame impulses, a saw sweep), triggers, parameter steps and a zero
/// attack. Audio-
/// rate modulation is not meaningful for its millisecond parameters.
#[test]
fn adsr_core_is_within_its_tolerance_of_std_adsr() {
    for c in adsr_cases() {
        run(&c);
    }
}

/// The envelope's comparisons.
fn adsr_cases() -> Vec<Case> {
    let t = Tolerance::Abs(ADSR_TOLERANCE);
    let o = ("out", "out");
    let triggers = "clock = { module = \"std.phasor\", freq = 7 }\n";
    let mut cases = vec![
        case(
            "adsr_core",
            "square gate",
            "attack_ms = 5, decay_ms = 30, sustain = 0.6, release_ms = 20",
            square(6.0),
            vec![("step.out", "gate", 1.0)],
            o,
            t,
        ),
        case(
            "adsr_core",
            "noise gate",
            "attack_ms = 1, decay_ms = 5, sustain = 0.4, release_ms = 3",
            noise(),
            vec![("sig.out", "gate", 2.0)],
            o,
            t,
        ),
        case(
            "adsr_core",
            "impulse gate",
            "attack_ms = 0.5, decay_ms = 2, sustain = 0.5, release_ms = 4",
            impulses(1500),
            vec![("sig.out", "gate", 1.0)],
            o,
            t,
        ),
        // The saw sweep as a gate: on above 0.5, ever faster.
        case(
            "adsr_core",
            "saw sweep gate",
            "attack_ms = 0.2, decay_ms = 1, sustain = 0.6, release_ms = 0.5",
            saw_sweep(0.25),
            vec![("sig.out", "gate", 2.0)],
            o,
            t,
        ),
        case(
            "adsr_core",
            "parameter steps",
            "attack_ms = 3, decay_ms = 20, sustain = 0.3, release_ms = 15",
            square(4.0) + "wobble = { module = \"std.phasor\", freq = 23 }\n",
            vec![
                ("step.out", "gate", 1.0),
                ("wobble.phase", "sustain", 0.5),
                ("wobble.phase", "decay_ms", 40.0),
                ("wobble.phase", "release_ms", 25.0),
            ],
            o,
            t,
        ),
        case(
            "adsr_core",
            "zero attack",
            "attack_ms = 0, decay_ms = 10, sustain = 1, release_ms = 0.1",
            square(9.0),
            vec![("step.out", "gate", 1.0)],
            o,
            t,
        ),
    ];
    // Triggers (the 7 Hz clock's wraps, wired by `stimulus_wiring`) while
    // the gate is on restart the attack.
    let mut retrigger = case(
        "adsr_core",
        "gate and triggers",
        "attack_ms = 8, decay_ms = 25, sustain = 0.5, release_ms = 40",
        square(3.0) + triggers,
        vec![("step.out", "gate", 1.0)],
        o,
        t,
    );
    retrigger.seconds = 0.5;
    cases.push(retrigger);
    cases
}

/// The comparisons of the pair whose composite is `composite`; empty for a
/// composite with none, which `every_validation_pair_is_compared` refuses.
fn comparisons(composite: &str) -> Vec<Case> {
    match composite {
        "svf_core" => filter_cases("svf_core", &["lp", "bp", "hp"], true),
        "onepole_core" => filter_cases("onepole_core", &["lp", "hp"], false),
        "lag_core" => lag_cases(),
        "adsr_core" => adsr_cases(),
        "osc_core" => osc_cases(),
        "delay_core" => delay_cases(),
        "tanh_shaper_core" => shaper_cases(),
        _ => Vec::new(),
    }
}

/// M2.10-4 review: every pair of `signal_lib::VALIDATION` has comparison
/// cases, each of that pair and against a stated tolerance, and together
/// they compare every output the pair lists (so a new pair cannot leave the
/// library demo's rule without being compared here).
#[test]
fn every_validation_pair_is_compared() {
    for pair in &signal_lib::VALIDATION {
        let cases = comparisons(pair.composite);
        assert!(
            !cases.is_empty(),
            "lib.{} has no comparison with {}: add its cases to `comparisons`",
            pair.composite,
            pair.native
        );
        assert!(cases.iter().all(|c| c.pair == pair.composite));
        for output in pair.outputs {
            assert!(
                cases.iter().any(|c| c.output.1 == *output),
                "lib.{}: output {output} is never compared",
                pair.composite
            );
        }
    }
}

/// AC4: one case per pair renders the same audio and log at k = 1, 64 and
/// 256 on 1 and 4 threads.
#[test]
fn the_validation_renders_are_deterministic_across_k_and_threads() {
    let cases = [
        filter_cases("svf_core", &["lp"], true).remove(4),
        filter_cases("onepole_core", &["lp"], false).remove(3),
        case(
            "lag_core",
            "noise",
            "rise_ms = 5, fall_ms = 50",
            noise(),
            vec![("sig.out", "in", 1.0)],
            ("out", "out"),
            Tolerance::Exact,
        ),
        case(
            "adsr_core",
            "square gate",
            "attack_ms = 5, decay_ms = 30, sustain = 0.6, release_ms = 20",
            square(6.0),
            vec![("step.out", "gate", 1.0)],
            ("out", "out"),
            Tolerance::Exact,
        ),
        case(
            "osc_core",
            "audio-rate pm",
            "freq = 220",
            audio_rate(),
            vec![("wobble.out", "pm", 0.3)],
            ("out", "out"),
            Tolerance::Exact,
        ),
        case(
            "delay_core",
            "audio-rate time",
            "time_ms = 5",
            noise() + &audio_rate(),
            vec![("sig.out", "in", 1.0), ("wobble.out", "time_ms", 1.0)],
            ("out", "out"),
            Tolerance::Exact,
        ),
        case(
            "tanh_shaper_core",
            "noise",
            "drive = 1",
            noise(),
            vec![("sig.out", "in", 1.0)],
            ("out", "out"),
            Tolerance::Exact,
        ),
    ];
    for c in &cases {
        let (native, composite) = c.output;
        let p = project(
            c,
            48_000,
            &format!("ref.{native}"),
            &format!("x.{composite}"),
        );
        let frames = 9_600;
        let base = render(&p, frames, 1, 1);
        for block in [1, 64, 256] {
            for threads in [1, 4] {
                let other = render(&p, frames, block, threads);
                let same = base.samples.len() == other.samples.len()
                    && base
                        .samples
                        .iter()
                        .zip(&other.samples)
                        .all(|(a, b)| a.to_bits() == b.to_bits());
                assert!(
                    same,
                    "{}: audio differs at k = {block}, {threads} threads",
                    c.pair
                );
                assert_eq!(
                    base.log, other.log,
                    "{}: log differs at k = {block}, {threads} threads",
                    c.pair
                );
            }
        }
    }
}
