//! M2.8-6, AC1, AC6, AC7 (`docs/semantics.md` §16): graphs with rate
//! divisors {1, 2, 3, 64, 1600} and vector ports of {1, 4, 256} elements,
//! run by the oracle and by the block engine, which must match bit for bit
//! (audio, log, final parameters and instance states) for every block size,
//! partition and thread count.
//!
//! The oracle's graph is the spec itself, with its cross-rate connections:
//! the oracle inserts its converters from the rule in §16. The engine's
//! plans come from `signal_graph::build_plan`, which inserts its own. The
//! types are the fixtures of `common::rates`.
//!
//! - `the_block_engine_matches_the_oracle_with_rates_and_vectors`: generated
//!   graphs ([`CASES`] cases, failures kept in `rates.proptest-regressions`),
//!   with feedback, modulation across rates, events, suspends and resumes,
//!   and swaps that add, remove (directly or suspend-then-swap) and rewire,
//!   including cutting a cross-rate connection, which removes its converter
//!   (suspended first, or not); each at three engine configurations.
//! - `the_rate_generator_covers_its_dimensions`: what those cases reach.
//! - `one_graph_with_every_divisor_and_size_matches_in_every_configuration`:
//!   a fixed graph, every block size of a matrix, partitions and threads.
//! - `a_panic_in_a_one_tick_call_discards_later_parameter_events`
//!   (auditor-1-002, auditor-1-003): a divisor-64 call of one tick that
//!   panics, with a parameter set after the tick in the same call.

mod common;

use std::collections::BTreeSet;

use common::rates::{DIVISORS, SIZES, divided_type, registry, vector_type};
use common::{Setup, compare, run_engine};
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;
use signal_core::{Curve, EventPayload, Feedthrough, InstanceAddress, PortShape, Registry};
use signal_graph::{ExecutionPlan, build_plan};
use signal_oracle::{Edit, ExternalEvent, Graph, Record, Script};

#[path = "rates/generator.rs"]
mod generator;

use generator::{Draw, Node, Spec, address, build, composite, draw, graph, port_address, setups};

/// The generated cases (fixed, whatever `PROPTEST_CASES` says).
const CASES: u32 = 48;

const REGRESSIONS: FileFailurePersistence = FileFailurePersistence::Direct(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/rates.proptest-regressions"
));

proptest! {
    #![proptest_config(ProptestConfig {
        cases: CASES,
        failure_persistence: Some(Box::new(REGRESSIONS)),
        ..ProptestConfig::default()
    })]

    #[test]
    fn the_block_engine_matches_the_oracle_with_rates_and_vectors(draw in draw()) {
        let registry = registry();
        let case = build(&registry, &draw);
        let oracle = signal_oracle::run(&registry, &case.graph, &case.script)
            .map_err(|e| TestCaseError::fail(e.to_string()))?;
        for setup in setups(draw.seed, case.script.frames) {
            let engine = run_engine(&registry, &case.plan, &case.swaps, &case.script, &setup, &oracle);
            if let Err(difference) = compare(&oracle, &engine) {
                return Err(TestCaseError::fail(format!("{setup:?}: {difference}")));
            }
        }
    }
}

/// The generator reaches what AC1 asks for over the cases' seeds: every
/// divisor and vector size, holds and decimates (shared, into parameters),
/// both feedthrough classes above divisor 1, feedback through a divided
/// state-output instance, converters added by a swap and removed (suspended
/// first, and directly), a removed source of a converter above divisor 1,
/// suspends of divided instances, and two sources meeting in a module
/// above divisor 1 (ADR 0054). Two vector sources of one size into one
/// input are too rare at these sizes to require; the fixed graph below
/// sums vectors in a `vec.add`.
#[test]
fn the_rate_generator_covers_its_dimensions() {
    let registry = registry();
    let mut divisors = BTreeSet::new();
    let mut sizes = BTreeSet::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let (mut suspended_converters, mut cuts, mut removed_sources) = (0, 0, 0);
    for seed in 0..u64::from(CASES) * 4 {
        let draw = Draw {
            seed,
            instances: 3 + (seed % 7) as usize,
            frames: 512,
            rate: 1_000,
            swaps: (seed % 3) as usize,
        };
        let case = build(&registry, &draw);
        suspended_converters += case.notes.suspended_converters;
        cuts += case.notes.cuts;
        removed_sources += case.notes.removed_sources;
        let plans: Vec<&ExecutionPlan> = std::iter::once(&case.plan).chain(&case.swaps).collect();
        for (v, plan) in plans.iter().enumerate() {
            let rate_of = |a: &InstanceAddress| {
                plan.instances
                    .iter()
                    .find(|i| i.address == *a)
                    .map(|i| i.descriptor.rate().unwrap().get())
            };
            let converters: BTreeSet<&InstanceAddress> = plan
                .instances
                .iter()
                .filter(|i| i.type_name.starts_with("core."))
                .map(|i| &i.address)
                .collect();
            for i in &plan.instances {
                let d = i.descriptor.rate().unwrap().get();
                divisors.insert(d);
                for p in i.descriptor.ports {
                    if let PortShape::Vector(n) = p.shape {
                        sizes.insert(n);
                    }
                }
                if i.type_name.starts_with("core.hold") {
                    seen.insert("hold");
                }
                let fed = plan
                    .sources
                    .keys()
                    .filter(|to| to.instance() == i.address)
                    .count();
                if i.address.to_string().starts_with("/s") && fed >= 2 && d > 1 {
                    seen.insert("signals meeting in a divided module");
                }
                if i.type_name.starts_with("core.decimate") {
                    seen.insert("decimate");
                }
                if d > 1 && !i.type_name.starts_with("core.") {
                    match i.descriptor.feedthrough {
                        Feedthrough::Direct => seen.insert("divided direct"),
                        Feedthrough::StateOutput => seen.insert("divided state-output"),
                    };
                }
                if v > 0
                    && converters.contains(&i.address)
                    && !plans[v - 1]
                        .instances
                        .iter()
                        .any(|p| p.address == i.address)
                {
                    seen.insert("converter added by a swap");
                }
            }
            for (to, sources) in &plan.sources {
                let from_converter = sources
                    .iter()
                    .filter(|s| converters.contains(&s.from.instance()))
                    .count();
                if from_converter > 0
                    && plan.instances.iter().any(|i| {
                        i.address == to.instance()
                            && i.descriptor.parameters.iter().any(|p| p.name == to.port())
                    })
                {
                    seen.insert("conversion into a parameter");
                }
                for s in sources {
                    let from = s.from.instance();
                    let position = |a: &InstanceAddress| plan.schedule.iter().position(|p| p == a);
                    let divided_state = plan.instances.iter().any(|i| {
                        i.address == from
                            && i.descriptor.feedthrough == Feedthrough::StateOutput
                            && rate_of(&from).unwrap() > 1
                    });
                    if divided_state && position(&from) >= position(&to.instance()) {
                        seen.insert("feedback through a divided state-output");
                    }
                }
            }
            for c in &converters {
                let targets = plan
                    .sources
                    .values()
                    .flatten()
                    .filter(|s| s.from.instance() == **c)
                    .count();
                if targets > 1 {
                    seen.insert("shared converter");
                }
            }
        }
        for e in &case.script.edits {
            let divided = case.plan.instances.iter().any(|i| {
                i.address == e.instance
                    && !i.type_name.starts_with("core.")
                    && i.descriptor.rate().unwrap().get() > 1
            });
            if divided && !e.resume {
                seen.insert("suspend of a divided instance");
            }
        }
    }
    assert_eq!(divisors, BTreeSet::from(DIVISORS), "divisors");
    assert_eq!(sizes, BTreeSet::from(SIZES), "vector sizes");
    for what in [
        "hold",
        "decimate",
        "divided direct",
        "divided state-output",
        "converter added by a swap",
        "conversion into a parameter",
        "feedback through a divided state-output",
        "shared converter",
        "suspend of a divided instance",
        "signals meeting in a divided module",
    ] {
        assert!(seen.contains(what), "the generator made no {what}");
    }
    assert!(
        suspended_converters > 0,
        "no converter suspended before its removal"
    );
    assert!(cuts > suspended_converters, "no converter removed directly");
    assert!(
        removed_sources > 0,
        "no removed source of a converter above divisor 1"
    );
}

/// The node `name` of type `type_name` with `parameters`.
fn node(name: &str, type_name: &str, parameters: &[(&str, f64)]) -> Node {
    Node {
        name: name.to_owned(),
        type_name: type_name.to_owned(),
        parameters: parameters.iter().map(|&(k, v)| (k.to_owned(), v)).collect(),
        rank: 0,
    }
}

fn wire(from: &str, to: &str, scale: Option<f64>) -> (String, String, Option<f64>) {
    (from.to_owned(), to.to_owned(), scale)
}

/// The engine's plan and the oracle's graph of `spec`.
fn both(registry: &Registry, spec: &Spec) -> (ExecutionPlan, Graph) {
    let plan = build_plan(&composite(spec), &[], registry, 1).unwrap();
    (plan, graph(spec, 1, 7))
}

/// Runs `script` at every setup in `setups`; each must equal the oracle.
fn matches(registry: &Registry, spec: &Spec, script: &Script, setups: &[Setup]) -> Vec<Record> {
    let (plan, graph) = both(registry, spec);
    let oracle = signal_oracle::run(registry, &graph, script).unwrap();
    for setup in setups {
        let engine = run_engine(registry, &plan, &[], script, setup, &oracle);
        if let Err(difference) = compare(&oracle, &engine) {
            panic!("{setup:?}: {difference}");
        }
    }
    oracle.log
}

/// One graph with every divisor of AC1 and every vector size: oscillators at
/// 1, 2, 3, 64 and 1600; spreads to vectors of 1, 4 and 256 elements, a gain
/// and a delay in a feedback loop at 64, mixes back to signals; holds into
/// the probe and into parameters (shared), decimates into the vectors (the
/// loop's input and the spread meet in a `vec.add`, ADR 0054); events
/// at frames that are no tick; a suspended and resumed divided instance.
/// Every block size, two partitions and one and four threads.
#[test]
fn one_graph_with_every_divisor_and_size_matches_in_every_configuration() {
    let registry = registry();
    let spec = Spec {
        nodes: vec![
            node("osc", "std.sine_osc", &[("freq", 440.0)]),
            node("s2", &divided_type("std.sine_osc", 2), &[("freq", 300.0)]),
            node("s3", &divided_type("std.sine_osc", 3), &[("freq", 200.0)]),
            node("l64", &divided_type("std.sine_osc", 64), &[("freq", 3.0)]),
            node(
                "l1600",
                &divided_type("std.sine_osc", 1600),
                &[("freq", 1.0)],
            ),
            node("v1", &vector_type("spread", 1, 2), &[]),
            node("v4", &vector_type("spread", 4, 64), &[]),
            node("v256", &vector_type("spread", 256, 1600), &[]),
            node("sum4", &vector_type("add", 4, 64), &[]),
            node("g4", &vector_type("gain", 4, 64), &[("gain", 0.5)]),
            node("dl4", &vector_type("delay", 4, 64), &[]),
            node("m1", &vector_type("mix", 1, 2), &[]),
            node("m4", &vector_type("mix", 4, 64), &[]),
            node("m256", &vector_type("mix", 256, 1600), &[]),
            node("ud3", &divided_type("std.unit_delay", 3), &[]),
            node("out", "oracle.probe", &[]),
        ],
        connections: vec![
            wire("osc.out", "v1.in", None),
            wire("s2.out", "v4.in", None),
            wire("l64.out", "v256.in", None),
            wire("v4.out", "sum4.a", None),
            wire("dl4.out", "sum4.b", Some(0.25)),
            wire("sum4.out", "g4.in", None),
            wire("l1600.out", "g4.gain", Some(0.5)),
            wire("g4.out", "dl4.in", None),
            wire("v1.out", "m1.in", None),
            wire("dl4.out", "m4.in", None),
            wire("v256.out", "m256.in", None),
            wire("s3.out", "ud3.in", None),
            wire("l64.out", "osc.freq", Some(100.0)),
            wire("osc.out", "out.in0", None),
            wire("s2.out", "out.in1", None),
            wire("ud3.out", "out.in2", None),
            wire("m1.out", "out.in3", None),
            wire("m4.out", "out.in4", None),
            wire("m256.out", "out.in5", None),
            wire("l64.out", "out.in6", Some(0.5)),
            wire("s2.out", "out.in7", Some(-1.0)),
        ],
    };
    let set = |frame, sequence, target: &str, payload| ExternalEvent {
        frame,
        sequence,
        target: port_address(target),
        payload,
    };
    let script = Script {
        sample_rate: 48_000,
        seed: 11,
        frames: 4_800,
        events: vec![
            set(101, 1, "s3.freq", EventPayload::Set(500.0)),
            set(
                1_601,
                2,
                "g4.gain",
                EventPayload::Ramp {
                    to: -1.0,
                    frames: 700,
                    curve: Curve::Linear,
                },
            ),
            set(3_203, 3, "v256.gain", EventPayload::Set(0.25)),
        ],
        edits: vec![
            Edit {
                frame: 1_000,
                instance: address("l64"),
                resume: false,
            },
            Edit {
                frame: 1_130,
                instance: address("l64"),
                resume: true,
            },
        ],
        swaps: Vec::new(),
        inputs: Vec::new(),
    };
    let mut setups = Vec::new();
    for block in [1, 3, 64, 256] {
        for threads in [1, 4] {
            for splits in [Vec::new(), vec![63, 64, 65, 1_599, 1_601, 3_201]] {
                setups.push(Setup {
                    block,
                    threads,
                    splits,
                });
            }
        }
    }
    let (plan, _) = both(&registry, &spec);
    let converters: Vec<&str> = plan
        .instances
        .iter()
        .filter(|i| i.type_name.starts_with("core."))
        .map(|i| i.type_name)
        .collect();
    for d in DIVISORS {
        assert!(
            plan.instances
                .iter()
                .any(|i| i.descriptor.rate().unwrap().get() == d),
            "divisor {d}"
        );
    }
    assert!(converters.iter().any(|t| t.starts_with("core.hold")));
    assert!(converters.iter().any(|t| t.starts_with("core.decimate")));
    matches(&registry, &spec, &script, &setups);
}

/// auditor-1-002 and -003: `fail.d64` panics in a call whose tick sees its
/// `arm` at 1 (set at frame 10), at its tick 64; a set at frame 65, after
/// that tick in the same call, must be discarded as `muted`, as one frame
/// at a time does. Only partitions where tick 64 is alone in its call are
/// exact (`docs/semantics.md` §14); every one here is: blocks of 1, 2, 3, 7
/// and 64, and of 128 and 256 split at 1 and 66 (the call `[1, 66)`).
#[test]
fn a_panic_in_a_one_tick_call_discards_later_parameter_events() {
    let registry = registry();
    let spec = Spec {
        nodes: vec![
            node("fail", "fail.d64", &[]),
            node("out", "oracle.probe", &[]),
        ],
        connections: vec![wire("fail.out", "out.in0", None)],
    };
    let set = |frame, sequence, value| ExternalEvent {
        frame,
        sequence,
        target: port_address("fail.arm"),
        payload: EventPayload::Set(value),
    };
    let script = Script {
        sample_rate: 48_000,
        seed: 3,
        frames: 300,
        events: vec![set(10, 1, 1.0), set(65, 2, 0.5)],
        edits: Vec::new(),
        swaps: Vec::new(),
        inputs: Vec::new(),
    };
    let mut setups = Vec::new();
    for threads in [1, 4] {
        for block in [1, 2, 3, 7, 64] {
            setups.push(Setup {
                block,
                threads,
                splits: Vec::new(),
            });
        }
        for block in [128, 256] {
            setups.push(Setup {
                block,
                threads,
                splits: vec![1, 66],
            });
        }
    }
    let log = matches(&registry, &spec, &script, &setups);
    assert!(log.iter().any(|r| matches!(
        r,
        Record::Fault { frame: 64, address, .. } if *address == self::address("fail")
    )));
    assert!(log.iter().any(|r| matches!(
        r,
        Record::Discard {
            frame: 65,
            reason: signal_oracle::DiscardReason::Muted,
            ..
        }
    )));
    assert!(
        !log.iter()
            .any(|r| matches!(r, Record::Event { frame: 65, .. }))
    );
}
