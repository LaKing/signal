//! Every type of the standard library, registered with its cost.

use signal_core::{
    DirectPrimitive, ModuleType, Primitive, Registry, RegistryError, StateOutputPrimitive,
};

use super::{
    Abs, Add, Adsr, AllpassDelay, And, Atan2, AudioIn, AudioInMono, AudioInMonoPass, AudioInPass,
    AudioOut, AudioOut51, AudioOut71, AudioOutMono, AudioOutQuad, AudioTap, AudioTap51, AudioTap71,
    AudioTapMono, AudioTapQuad, Biquad, Body2d, Buffer1k, Buffer1m, Buffer64k, Clamp, ClockDiv,
    Comb, Compare, Const, Cos, Count, Counter, DcBlock, Delay, Div, Edge, Exciter, Exp, ExpEnv,
    FdnReverb, Floor, FmOp, Fract, Frames, Gain, Integrator, Ladder, Lag, Latch, LatencyProbe, Lfo,
    Log, Markov, MassSpring, Max, Merge, Mesh2d, Meter, Min, Mix, Mod, Modal, Mul, Neg, Noise, Not,
    NoteSeq, OnePole, Or, Osc, Pan, Particles, Phasor, Playhead, Pow, Prefer, Random, Round, Route,
    SampleHold, SampleRate, Sampler, Scale, Select, Sign, Sin, SinCycles, SineOsc, Spectrum, Sqrt,
    StepSeq, StepSeq8, StringModel, Sub, Svf, Tan, Tanh, TanhShaper, TanhShaperOs8, ToEvents,
    Transport, UnitDelay, VoiceAlloc, Wavetable, audio_layouts, control_in, data_out, device_in,
    device_out, markov, pattern, sampler, source_pass, vector,
};

/// Each `std.*` type's static cost in ns per frame per instance: the seat's
/// per-primitive medians of `docs/benchmarks.md` (M2-5, one frame at a time),
/// rounded up. The engine groups cheap units into tasks by them (ADR 0019
/// §2) and takes a plan's worker budget from them; they never change the
/// output. The second group (M2.10-6) is every type without a figure before
/// whose median, less the run's host offset, was at least twice the engine's
/// default of 20 ns (`docs/benchmarks.md` "Idle cost, part 2 (M2.10-6)").
/// The third group is the M2.10 native DSP primitives, each measured when it
/// was added.
/// The visual-rate types (`std.mesh2d`, `std.particles`, `std.body2d`) are
/// left out: the estimate does not divide by a rate divisor, so a per-tick
/// figure would overstate them up to 800 times. Every other type takes the
/// engine's default.
pub const COST_NS: [(&str, u32); 77] = [
    ("std.abs", 11),
    ("std.add", 11),
    ("std.adsr", 44),
    ("std.audio_out", 12),
    ("std.clamp", 18),
    ("std.clock_div", 21),
    ("std.dc_block", 18),
    ("std.delay", 23),
    ("std.edge", 19),
    ("std.exp_env", 34),
    ("std.gain", 15),
    ("std.lag", 25),
    ("std.lfo", 20),
    ("std.max", 12),
    ("std.min", 12),
    ("std.mix", 32),
    ("std.mul", 12),
    ("std.noise", 9),
    ("std.onepole", 17),
    ("std.osc", 25),
    ("std.pan", 19),
    ("std.sample_hold", 15),
    ("std.scale", 19),
    ("std.sine_osc", 19),
    ("std.step_seq", 57),
    ("std.sub", 12),
    ("std.svf", 22),
    ("std.tanh_shaper", 30),
    ("std.transport", 29),
    ("std.unit_delay", 12),
    // M2.10-6: `signal --json bench`, 2026-10-18 23:32 UTC, host offset 12.2 ns.
    ("std.buffer1k", 55),
    ("std.buffer1m", 60),
    ("std.buffer64k", 56),
    ("std.count", 71),
    ("std.index1024", 1845),
    ("std.index256", 486),
    ("std.index64", 136),
    ("std.ladder", 91),
    ("std.mass_spring", 44),
    ("std.mesh2d_audio", 674),
    ("std.pack1024", 3488),
    ("std.pack16", 62),
    ("std.pack256", 904),
    ("std.pack64", 224),
    ("std.reduce1024", 2746),
    ("std.reduce16", 48),
    ("std.reduce256", 707),
    ("std.reduce64", 177),
    ("std.step_seq8", 49),
    ("std.table1024", 3109),
    ("std.table16", 80),
    ("std.table256", 753),
    ("std.table64", 216),
    ("std.table8", 54),
    ("std.unpack1024", 3714),
    ("std.unpack16", 68),
    ("std.unpack256", 985),
    ("std.unpack64", 255),
    ("std.vadd1024", 5344),
    ("std.vadd16", 93),
    ("std.vadd256", 1347),
    ("std.vadd64", 354),
    ("std.vadd8", 49),
    ("std.vmul1024", 5482),
    ("std.vmul16", 91),
    ("std.vmul256", 1409),
    ("std.vmul64", 359),
    ("std.vmul8", 51),
    // M2.10, the native DSP primitives: `signal --json bench --seconds 0.5`,
    // release, 2026-10-19 22:16 UTC (after the review fixes), load average
    // 9–18 (shared host), host offset 13.1 ns (the median difference over the
    // first 30 entries; `std.svf` read 22.3 against its 22, `std.ladder` 94.7
    // against 91). Each is the median less that offset, rounded up.
    ("std.allpass_delay", 31),
    ("std.biquad", 29),
    ("std.comb", 32),
    ("std.fdn_reverb", 72),
    ("std.fm_op", 42),
    ("std.wavetable", 32),
    // M2.10-8 (indicative, pending the operator's device check):
    // `signal --json bench --seconds 0.5`, release, 2026-10-20 01:17 CEST,
    // devpanel sandbox, host offset 11.1 ns. The bench feeds every vector
    // input with its saw, so `std.modal` is measured with all 192 per-mode
    // rows changing on every frame (every mode recomputed every frame); with
    // the rows unconnected it costs about a tenth of that
    // (`docs/benchmarks.md`, "The modal bank and exciter"). The figure is
    // per type, not per setting: the worst case, 64 modes with every
    // parameter modulated, measured about 4.6–5.1 µs per frame at the
    // primitive level (16 modes about 1.4–1.6 µs; static 0.27 and 0.12 µs),
    // so a bank of 64 fully modulated modes costs about five times this
    // estimate (review of M2.10-8; the same section).
    ("std.exciter", 47),
    ("std.modal", 956),
    // M3 (promoted 2026-10-23): `std.tanh_shaper`'s 30 scaled by the
    // experiment's measured ratio, 249 against 55 ns per frame at drive 20
    // (`signal bench --only`, `experiments/m3-tanh-aliasing/README.md`, CPU),
    // rounded up.
    ("std.tanh_shaper_os8", 136),
];

/// Registers every `std.*` primitive type in `registry`, with its static
/// cost ([`COST_NS`]).
///
/// Fails with [`RegistryError::DuplicateTypeName`] if one of the names is
/// already registered (for example when called twice on the same registry);
/// the types before it in the table above stay registered.
pub fn register(registry: &mut Registry) -> Result<(), RegistryError> {
    for module_type in [
        direct::<SineOsc>(),
        direct::<ExpEnv>(),
        direct::<Mul>(),
        direct::<Add>(),
        direct::<TanhShaper>(),
        direct::<DcBlock>(),
        state_output::<UnitDelay>(),
        direct::<Lfo>(),
        direct::<Noise>(),
        direct::<Transport>(),
        direct::<AudioOut>(),
        direct::<AudioTap>(),
        direct::<AudioIn>(),
        direct::<AudioInMono>(),
        direct::<AudioInPass>(),
        direct::<AudioInMonoPass>(),
        direct::<AudioOutMono>(),
        direct::<AudioOutQuad>(),
        direct::<AudioOut51>(),
        direct::<AudioOut71>(),
        direct::<AudioTapMono>(),
        direct::<AudioTapQuad>(),
        direct::<AudioTap51>(),
        direct::<AudioTap71>(),
        direct::<Osc>(),
        direct::<Svf>(),
        direct::<OnePole>(),
        direct::<Adsr>(),
        direct::<Lag>(),
        state_output::<Delay>(),
        direct::<Mix>(),
        direct::<Pan>(),
        direct::<Gain>(),
        direct::<Sub>(),
        direct::<Min>(),
        direct::<Max>(),
        direct::<Abs>(),
        direct::<Scale>(),
        direct::<Clamp>(),
        direct::<SampleHold>(),
        direct::<Edge>(),
        direct::<ClockDiv>(),
        direct::<Merge>(),
        direct::<StepSeq>(),
        direct::<StringModel>(),
        direct::<Modal>(),
        direct::<MassSpring>(),
        direct::<Exciter>(),
        direct::<Count>(),
        direct::<VoiceAlloc>(),
        direct::<Particles>(),
        direct::<Mesh2d<false>>(),
        direct::<Mesh2d<true>>(),
        direct::<Body2d>(),
        direct::<Div>(),
        direct::<Neg>(),
        direct::<Mod>(),
        direct::<Fract>(),
        direct::<Floor>(),
        direct::<Round>(),
        direct::<Sign>(),
        direct::<Sqrt>(),
        direct::<Exp>(),
        direct::<Log>(),
        direct::<Pow>(),
        direct::<Sin>(),
        direct::<Cos>(),
        direct::<Tan>(),
        direct::<Tanh>(),
        direct::<Atan2>(),
        direct::<SinCycles>(),
        direct::<Const>(),
        direct::<SampleRate>(),
        direct::<Frames>(),
        direct::<Compare>(),
        direct::<Select>(),
        direct::<And>(),
        direct::<Or>(),
        direct::<Not>(),
        direct::<Phasor>(),
        direct::<Counter>(),
        direct::<Integrator>(),
        direct::<Buffer1k>(),
        direct::<Buffer64k>(),
        direct::<Buffer1m>(),
        direct::<Latch>(),
        direct::<ToEvents>(),
        direct::<Route>(),
        direct::<Random>(),
        direct::<NoteSeq>(),
        direct::<StepSeq8>(),
        direct::<Ladder>(),
        direct::<Biquad>(),
        direct::<Comb>(),
        direct::<AllpassDelay>(),
        direct::<FdnReverb>(),
        direct::<FmOp>(),
        direct::<Wavetable>(),
        direct::<Playhead>(),
        direct::<TanhShaperOs8>(),
        direct::<Prefer>(),
        direct::<Spectrum<512>>(),
        direct::<Spectrum<2048>>(),
        direct::<LatencyProbe>(),
        direct::<Meter>(),
        direct::<Markov>(),
        direct::<Sampler>(),
    ] {
        registry.register(module_type)?;
    }
    // ADR 0028 §3, §4: the sequencers take a pattern, compiled into their
    // table when the plan is built.
    registry.set_table_rule("std.note_seq", pattern::NOTE_RULE);
    registry.set_table_rule("std.step_seq8", pattern::STEP_RULE);
    // ADR 0056 §4: the chain's moves.
    registry.set_table_rule("std.markov", markov::CHAIN_RULE);
    // ADR 0056 §1, §2: a sample pattern's WAV, read with the project.
    registry.set_table_rule("std.sampler", sampler::SAMPLE_RULE);
    // ADR 0033: a sequencer counts ticks or follows a position, not both.
    registry.exclusive_inputs("std.note_seq", "tick", "follow");
    registry.exclusive_inputs("std.step_seq8", "tick", "follow");
    // ADR 0035 §3: inside an included project, the audio sink is planned
    // as its tap.
    registry.set_sink_tap("std.audio_out", "std.audio_tap");
    // ADR 0038 §2: the other layouts' sinks, and theirs.
    for (sink, tap) in audio_layouts::SINKS {
        registry.set_sink_tap(sink, tap);
    }
    for module_type in vector::types() {
        registry.register(*module_type)?;
    }
    // ADR 0038 §2: the discrete layouts' sinks, each width's, and theirs.
    for module_type in device_out::types() {
        registry.register(*module_type)?;
    }
    for (sink, tap) in device_out::sink_taps() {
        registry.set_sink_tap(sink, tap);
    }
    // ADR 0057 §2: the data slots' sinks, each width's, tapped as discrete.
    for module_type in data_out::types() {
        registry.register(*module_type)?;
    }
    for (sink, tap) in data_out::sink_taps() {
        registry.set_sink_tap(sink, tap);
    }
    // ADR 0057 §1: the control slots' sources, each width's.
    for module_type in control_in::types() {
        registry.register(*module_type)?;
    }
    // ADR 0038 §2, §7: the discrete capture sides' sources, each width's.
    for module_type in device_in::types() {
        registry.register(*module_type)?;
    }
    // ADR 0038 §7: a capture side inside another project, each width's.
    for module_type in source_pass::types() {
        registry.register(*module_type)?;
    }
    for (name, ns) in COST_NS {
        registry.set_cost(name, ns);
    }
    for (name, input) in BRIDGE_INPUTS {
        registry.restrict_input(name, input, "std.count", "window");
    }
    Ok(())
}

/// The bridge inputs (`crate::bridge`): each takes one `std.count.window`
/// at scale 1, and the plan refuses anything else there (ADR 0024).
const BRIDGE_INPUTS: [(&str, &str); 4] = [
    ("std.particles", "emit"),
    ("std.particles", "impulse"),
    ("std.mesh2d", "strike"),
    ("std.body2d", "kick"),
];

pub(super) fn direct<T: DirectPrimitive + Default + 'static>() -> ModuleType {
    ModuleType {
        descriptor: T::describe(),
        create: || Primitive::Direct(Box::new(T::default())),
    }
}

fn state_output<T: StateOutputPrimitive + Default + 'static>() -> ModuleType {
    ModuleType {
        descriptor: T::describe(),
        create: || Primitive::StateOutput(Box::new(T::default())),
    }
}
