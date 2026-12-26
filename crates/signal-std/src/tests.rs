use signal_core::{EventPayload, RateDivisor, Registry, RegistryError};

use super::catalogue::{COST_NS, direct, register};
use super::{
    MAX_TICKS_PER_EVENT, Mul, category, control_in, data_out, device_in, device_out, pattern,
    round_half_up, source_pass, tick_count, vector,
};

const NAMES: [&str; 88] = [
    "std.sine_osc",
    "std.exp_env",
    "std.mul",
    "std.add",
    "std.tanh_shaper",
    "std.dc_block",
    "std.unit_delay",
    "std.lfo",
    "std.noise",
    "std.transport",
    "std.audio_out",
    "std.audio_tap",
    "std.audio_in",
    "std.audio_in_mono",
    "std.audio_in_pass",
    "std.audio_in_mono_pass",
    "std.audio_out_mono",
    "std.audio_out_quad",
    "std.audio_out_5_1",
    "std.audio_out_7_1",
    "std.audio_tap_mono",
    "std.audio_tap_quad",
    "std.audio_tap_5_1",
    "std.audio_tap_7_1",
    "std.osc",
    "std.svf",
    "std.onepole",
    "std.adsr",
    "std.lag",
    "std.delay",
    "std.mix",
    "std.pan",
    "std.gain",
    "std.sub",
    "std.min",
    "std.max",
    "std.abs",
    "std.scale",
    "std.clamp",
    "std.sample_hold",
    "std.edge",
    "std.clock_div",
    "std.merge",
    "std.step_seq",
    "std.string",
    "std.modal",
    "std.mass_spring",
    "std.exciter",
    "std.count",
    "std.particles",
    "std.mesh2d",
    "std.mesh2d_audio",
    "std.body2d",
    "std.div",
    "std.neg",
    "std.mod",
    "std.fract",
    "std.floor",
    "std.round",
    "std.sign",
    "std.sqrt",
    "std.exp",
    "std.log",
    "std.pow",
    "std.sin",
    "std.cos",
    "std.tan",
    "std.tanh",
    "std.atan2",
    "std.sin_cycles",
    "std.const",
    "std.sample_rate",
    "std.frames",
    "std.compare",
    "std.select",
    "std.and",
    "std.or",
    "std.not",
    "std.phasor",
    "std.counter",
    "std.integrator",
    "std.buffer1k",
    "std.buffer64k",
    "std.buffer1m",
    "std.latch",
    "std.to_events",
    "std.route",
    "std.random",
];

/// M2.11-1: the sequencers of ADR 0028 §6, category `event`, each with
/// its pattern kind.
const SEQUENCERS: [&str; 2] = ["std.note_seq", "std.step_seq8"];

/// M2.11-2: the transistor-ladder filter.
const LADDER: [&str; 1] = ["std.ladder"];

/// ADR 0033: the position signal.
const PLAYHEAD: [&str; 1] = ["std.playhead"];

/// ADR 0044 §4: a polyphonic slot's allocator.
const POLY: [&str; 1] = ["std.voice_alloc"];

/// ADR 0035 §5, ADR 0037 §6: the fallback input.
const PREFER: [&str; 1] = ["std.prefer"];

/// M3: the oversampled shaper, promoted from the lab.
const SHAPER_OS8: [&str; 1] = ["std.tanh_shaper_os8"];

/// M4 (ADR 0055): the analysis types.
const ANALYSIS: [&str; 3] = ["std.spectrum512", "std.spectrum2048", "std.latency_probe"];

/// M5 (ADR 0056): hierarchical time, state, samples.
const GENERATIVE: [&str; 3] = ["std.meter", "std.markov", "std.sampler"];

/// M2.10 (the owner's list): the native DSP primitives, with their
/// categories.
const DSP: [(&str, &str); 6] = [
    ("std.biquad", category::FILTER),
    ("std.comb", category::DELAY),
    ("std.allpass_delay", category::DELAY),
    ("std.fdn_reverb", category::DELAY),
    ("std.fm_op", category::GENERATOR),
    ("std.wavetable", category::GENERATOR),
];

/// The native DSP primitives are direct, at the master rate, in their
/// categories.
#[test]
fn the_dsp_primitives_are_direct_in_their_categories() {
    let mut registry = Registry::new();
    register(&mut registry).unwrap();
    for (name, group) in DSP {
        let d = registry.get(name).unwrap().descriptor;
        assert_eq!(d.category, Some(group), "{name}");
        assert_eq!(d.feedthrough, signal_core::Feedthrough::Direct, "{name}");
        assert_eq!(d.rate(), Some(RateDivisor::ONE), "{name}");
    }
}

/// M2.11-2 AC1: `std.ladder` is a direct `filter` at the master rate.
#[test]
fn the_ladder_is_a_direct_filter() {
    let mut registry = Registry::new();
    register(&mut registry).unwrap();
    let d = registry.get("std.ladder").unwrap().descriptor;
    assert_eq!(d.category, Some(category::FILTER));
    assert_eq!(d.feedthrough, signal_core::Feedthrough::Direct);
    assert_eq!(d.rate(), Some(RateDivisor::ONE));
}

/// M2.10-6: every name in [`COST_NS`] is a registered type, and the
/// registry holds its cost after `register`, so no entry is silently
/// lost to a misspelt or renamed type (`Registry::set_cost` checks
/// nothing).
#[test]
fn every_cost_names_a_registered_type() {
    let mut registry = Registry::new();
    register(&mut registry).unwrap();
    for (name, ns) in COST_NS {
        assert!(registry.get(name).is_some(), "{name} is not registered");
        assert_eq!(registry.cost(name), Some(ns), "{name}");
    }
}

/// A `Set` counts at most the transport's largest per-frame count, so a
/// sequencer's work per event is bounded.
#[test]
fn a_tick_set_counts_at_most_the_transport_s_largest() {
    assert_eq!(tick_count(EventPayload::Trigger), 1);
    assert_eq!(tick_count(EventPayload::Set(20.0)), 20);
    assert_eq!(tick_count(EventPayload::Set(6400.0)), 6400);
    assert_eq!(tick_count(EventPayload::Set(1e9)), MAX_TICKS_PER_EVENT);
    assert_eq!(tick_count(EventPayload::Set(-3.0)), 0);
    assert_eq!(tick_count(EventPayload::Set(f64::NAN)), 0);
    // 400 bpm at 960 ppq and 1 Hz: at most 6401 ticks in a frame.
    assert_eq!(400 * 960 / 60 + 1, MAX_TICKS_PER_EVENT + 1);
}

#[test]
fn the_sequencers_take_their_pattern_kinds() {
    let mut registry = Registry::new();
    register(&mut registry).unwrap();
    for (name, kind) in SEQUENCERS.into_iter().zip([pattern::NOTES, pattern::STEPS]) {
        let d = registry.get(name).unwrap().descriptor;
        assert_eq!(d.category, Some(category::EVENT), "{name}");
        assert_eq!(registry.table_rule(name).map(|r| r.kind), Some(kind));
    }
    assert!(registry.table_rule("std.step_seq").is_none());
}

#[test]
fn register_adds_every_type_under_its_name() {
    let mut registry = Registry::new();
    register(&mut registry).unwrap();
    assert_eq!(
        registry.len(),
        NAMES.len()
            + SEQUENCERS.len()
            + LADDER.len()
            + PLAYHEAD.len()
            + POLY.len()
            + PREFER.len()
            + SHAPER_OS8.len()
            + ANALYSIS.len()
            + GENERATIVE.len()
            + DSP.len()
            + vector::types().len()
            + device_out::types().len()
            + data_out::types().len()
            + control_in::types().len()
            + device_in::types().len()
            + source_pass::types().len()
    );
    let vectors = vector::types()
        .iter()
        .chain(device_out::types())
        .chain(data_out::types())
        .chain(control_in::types())
        .chain(device_in::types())
        .chain(source_pass::types())
        .map(|t| t.descriptor.type_name);
    for name in NAMES
        .into_iter()
        .chain(SEQUENCERS)
        .chain(LADDER)
        .chain(PLAYHEAD)
        .chain(POLY)
        .chain(PREFER)
        .chain(SHAPER_OS8)
        .chain(ANALYSIS)
        .chain(GENERATIVE)
        .chain(DSP.map(|(name, _)| name))
        .chain(vectors)
    {
        let module_type = registry.get(name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!(module_type.descriptor.type_name, name);
        assert_eq!(
            (module_type.create)().feedthrough(),
            module_type.descriptor.feedthrough,
            "{name}: `create` matches the declared class"
        );
    }
}

#[test]
fn registering_twice_is_refused_as_a_duplicate_name() {
    let mut registry = Registry::new();
    register(&mut registry).unwrap();
    assert_eq!(
        register(&mut registry),
        Err(RegistryError::DuplicateTypeName("std.sine_osc"))
    );
    assert_eq!(
        registry.len(),
        NAMES.len()
            + SEQUENCERS.len()
            + LADDER.len()
            + PLAYHEAD.len()
            + POLY.len()
            + PREFER.len()
            + SHAPER_OS8.len()
            + ANALYSIS.len()
            + GENERATIVE.len()
            + DSP.len()
            + vector::types().len()
            + device_out::types().len()
            + data_out::types().len()
            + control_in::types().len()
            + device_in::types().len()
            + source_pass::types().len()
    );

    // A type registered first under a std name blocks that name.
    let mut registry = Registry::new();
    registry.register(direct::<Mul>()).unwrap();
    assert_eq!(
        register(&mut registry),
        Err(RegistryError::DuplicateTypeName("std.mul"))
    );
}

/// AC1, AC3: every std type has a category, and only from [`category::ALL`].
#[test]
fn every_type_has_a_category_of_the_vocabulary() {
    let mut registry = Registry::new();
    register(&mut registry).unwrap();
    for module_type in registry.iter() {
        let d = module_type.descriptor;
        let category = d.category.unwrap_or_else(|| panic!("{}", d.type_name));
        assert!(
            category::ALL.contains(&category),
            "{}: {category}",
            d.type_name
        );
    }
    let vectors = vector::types().iter().map(|t| t.descriptor.type_name);
    // The M2.10-2 types (`std.merge`, ADR 0054, sits among the event types before them).
    for name in NAMES[53..].iter().copied().chain(vectors) {
        let d = registry.get(name).unwrap().descriptor;
        assert_eq!(d.category, Some(category::CORE), "{name}");
        assert_eq!(d.feedthrough, signal_core::Feedthrough::Direct, "{name}");
        assert_eq!(d.rate(), Some(RateDivisor::ONE), "{name}");
    }
    // M2.10-2 AC1, AC4: the core set's earlier state and event types keep
    // the groups M2.10-1 gave them.
    for (name, group) in [
        ("std.unit_delay", category::CORE),
        ("std.delay", category::DELAY),
        ("std.lag", category::FILTER),
        ("std.onepole", category::FILTER),
        ("std.sample_hold", category::EVENT),
        ("std.edge", category::EVENT),
        ("std.clock_div", category::EVENT),
        ("std.merge", category::EVENT),
    ] {
        assert_eq!(registry.get(name).unwrap().descriptor.category, Some(group));
    }
}

#[test]
fn port_and_parameter_names_are_unique_per_type() {
    let mut registry = Registry::new();
    register(&mut registry).unwrap();
    for module_type in registry.iter() {
        let d = module_type.descriptor;
        let mut names: Vec<&str> = d.ports.iter().map(|p| p.name).collect();
        names.extend(d.parameters.iter().map(|p| p.name));
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "{}", d.type_name);
        for p in d.parameters {
            assert!(
                p.range.min <= p.default && p.default <= p.range.max,
                "{}.{}",
                d.type_name,
                p.name
            );
        }
    }
}

#[test]
fn round_half_up_rounds_ties_up() {
    assert_eq!(round_half_up(0.5), 1.0);
    assert_eq!(round_half_up(1.5), 2.0);
    assert_eq!(round_half_up(2.4999), 2.0);
    assert_eq!(round_half_up(-0.5), 0.0);
    assert_eq!(round_half_up(-2.5), -2.0);
    assert_eq!(round_half_up(-2.6), -3.0);
}
