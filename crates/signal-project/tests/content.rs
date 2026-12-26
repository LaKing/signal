//! ADR 0035 and ADR 0037, phase 1 (offline): projects included as
//! instances and slots, resolved by `signal-project` into ordinary composite
//! instances before the graph sees them.
//!
//! - Seeds (ADR 0035 test 3): an include draws the streams it draws alone;
//!   another `seed` changes them; two same-seed includes are identical; the
//!   host's seed leaves includes alone.
//! - Canonical order (test 4): sums whose association depends on source
//!   addresses (`/a`, `/q`, `/z` and a converter) are bit-identical
//!   included under `/m`.
//! - Refusals (test 8): a direct and an indirect cycle, depth 9, a sink
//!   without a tap.
//! - Rate (test 9): a 48 kHz include in a 96 kHz host equals itself rendered
//!   alone at 96 kHz, and the rate is noted.
//! - Diagnostics located in included files; `[exports]` in `project.toml`
//!   checked and meaning nothing alone; `set`; the manifest's fields.
//! - Slots (ADR 0037 tests 1–3, 7): plans byte-identical to the explicit
//!   form for a composite, a primitive and a project; the interface inline,
//!   from a project template and from `lib.voice` alike; the empty slot;
//!   interface resolution and matching diagnostics, located by line and
//!   column; the library templates read.
//!
//! Fixtures are written into fresh folders under the target's temporary
//! directory; the committed projects are only read.

use std::fs;
use std::path::{Path, PathBuf};

use signal_core::{PortAddress, Registry};
use signal_engine::{Engine, EngineConfig, Schedule};
use signal_graph::ExecutionPlan;
use signal_project::{Diagnostic, Project};

#[path = "content/includes.rs"]
mod includes;
#[path = "content/interfaces.rs"]
mod interfaces;

use includes::{NOISY, noisy_host};

fn registry() -> Registry {
    let mut registry = Registry::new();
    signal_std::register(&mut registry).unwrap();
    registry
}

/// A fresh folder for the fixture `name`.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("content")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes `files` (relative path, text) under `dir`.
fn write(dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

fn load(dir: &Path) -> Project {
    Project::load(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
}

fn plan(dir: &Path) -> ExecutionPlan {
    let project = load(dir);
    match project.plan(&registry()) {
        Ok(planned) => planned.plan,
        Err(errors) => panic!("{}: {errors:#?}", dir.display()),
    }
}

/// The diagnostics loading and planning `dir` gives, as text.
fn problems(dir: &Path) -> Vec<String> {
    let found: Vec<Diagnostic> = match Project::load(dir) {
        Err(signal_project::LoadError::Invalid(found)) => found,
        Err(other) => panic!("{other}"),
        Ok(project) => match project.plan(&registry()) {
            Err(found) => found,
            Ok(planned) => planned.warnings,
        },
    };
    found.iter().map(ToString::to_string).collect()
}

fn has(problems: &[String], parts: &[&str]) -> bool {
    problems
        .iter()
        .any(|p| parts.iter().all(|part| p.contains(part)))
}

/// The plan as `signal render --plan-json` would dump it.
fn dump(plan: &ExecutionPlan) -> String {
    serde_json::to_string_pretty(plan).unwrap()
}

/// `frames` of `plan` at `rate` and `seed`, in blocks of `k` on `threads`
/// threads: every frame's value of each signal output in `ports`.
fn capture(
    plan: &ExecutionPlan,
    (rate, seed): (u32, u64),
    frames: usize,
    (k, threads): (usize, usize),
    ports: &[&str],
) -> Vec<Vec<f64>> {
    let registry = registry();
    let config = EngineConfig {
        threads,
        schedule: if threads > 1 {
            Schedule::FORCED
        } else {
            Schedule::DEFAULT
        },
        ..EngineConfig::new(rate, seed)
    };
    let mut engine = Engine::new(plan, &registry, config, Vec::new()).unwrap();
    let rows: Vec<usize> = ports
        .iter()
        .map(|p| {
            let port: PortAddress = p.parse().unwrap();
            engine
                .signal_output_index(&port)
                .unwrap_or_else(|| panic!("no signal output {p}"))
        })
        .collect();
    let mut out = vec![Vec::with_capacity(frames); ports.len()];
    let mut done = 0;
    while done < frames {
        let ran = engine.run_block(k.min(frames - done));
        assert!(ran > 0);
        for f in 0..ran {
            for (values, &row) in out.iter_mut().zip(&rows) {
                values.push(engine.signal_output_at(row, f).unwrap());
            }
        }
        done += ran;
    }
    out
}

/// The audio a project records alone (`audio.wav` before f32), per
/// channel.
fn alone(dir: &Path, rate: Option<u32>, frames: u64) -> [Vec<f64>; 2] {
    let project = load(dir);
    let registry = registry();
    let plan = project.plan(&registry).unwrap().plan;
    let config = EngineConfig::new(rate.unwrap_or(project.sample_rate), project.seed);
    let mut engine = Engine::new(&plan, &registry, config, Vec::new()).unwrap();
    let rendered = signal_output::render(&mut engine, frames).unwrap();
    let l = rendered.samples.iter().step_by(2).copied().collect();
    let r = rendered
        .samples
        .iter()
        .skip(1)
        .step_by(2)
        .copied()
        .collect();
    [l, r]
}

fn bits(values: &[f64]) -> Vec<u64> {
    values.iter().map(|v| v.to_bits()).collect()
}

/// The `moog_voice`-like composite slot fixtures: a voice composite, a
/// sequencer-free host playing it from constants.
const VOICE: &str = r#"schema_version = 1
[composite]
name = "voice"
[instances]
osc = { module = "std.sine_osc" }
amp = { module = "std.mul" }
vol = { module = "std.gain" }
[wiring]
connections = [ { from = "osc.out", to = "amp.a" }, { from = "amp.out", to = "vol.in" } ]
[exports]
inputs = { hz = "osc.freq", gate = "amp.b" }
outputs = { out = "vol.out" }
parameters = { level = "vol.db" }
"#;

const DECK: &str = r#"schema_version = 1
[interface]
name = "deck"
[inputs]
position = { kind = "control" }
[outputs]
l = { kind = "audio" }
r = { kind = "audio" }
"#;

/// A host with `synth` written as `entry`, and its wires on `synth`'s
/// ports `hz`, `gate` and `out`.
fn voice_host(name: &str, entry: &str, extra: &[(&str, &str)]) -> PathBuf {
    let dir = scratch(name);
    let host = format!(
        r#"schema_version = 1
[project]
name = "host"
sample_rate = 48000
[instances]
pitch = {{ module = "std.const", value = 220 }}
gate = {{ module = "std.const", value = 1 }}
synth = {entry}
out = {{ module = "std.audio_out" }}
[wiring]
connections = [
  {{ from = "pitch.out", to = "synth.hz" }},
  {{ from = "gate.out", to = "synth.gate" }},
  {{ from = "synth.out", to = "out.l" }},
  {{ from = "synth.out", to = "out.r", scale = 0.5 }},
]
"#
    );
    let mut files = vec![
        ("project.toml", host.as_str()),
        ("composites/voice.toml", VOICE),
    ];
    files.extend_from_slice(extra);
    write(&dir, &files);
    dir
}

/// ADR 0037 test 1: a slot loaded with a composite plans byte-identically
/// to the explicit instance, whether its interface is inline, from a
/// project template or from `lib.voice`, and renders identically on every
/// partition and thread count.
#[test]
fn a_slot_plans_as_the_explicit_instance() {
    let explicit = plan(&voice_host("slot-explicit", r#"{ module = "voice" }"#, &[]));
    let inline = r#"{ slot = { inputs = { hz = "frequency", gate = "gate", velocity = "control" }, outputs = { out = "audio" } }, load = "voice" }"#;
    let template = r#"{ slot = "voice_if", load = "voice" }"#;
    let template_file = r#"schema_version = 1
[interface]
name = "voice_if"
[inputs]
hz = { kind = "frequency" }
gate = "gate"
velocity = "control"
[outputs]
out = "audio"
"#;
    let library = r#"{ slot = "lib.voice", load = "voice" }"#;
    let forms = [
        voice_host("slot-inline", inline, &[]),
        voice_host(
            "slot-template",
            template,
            &[("interfaces/voice_if.toml", template_file)],
        ),
        voice_host("slot-library", library, &[]),
    ];
    for dir in &forms {
        let planned = plan(dir);
        assert_eq!(dump(&planned), dump(&explicit), "{}", dir.display());
    }
    let reference = capture(&explicit, (48_000, 0), 2_000, (1, 1), &["/synth/vol.out"]);
    let slotted = plan(&forms[2]);
    for k in [1, 64, 256] {
        for threads in [1, 2, 4, 8] {
            let run = capture(
                &slotted,
                (48_000, 0),
                2_000,
                (k, threads),
                &["/synth/vol.out"],
            );
            assert_eq!(
                bits(&run[0]),
                bits(&reference[0]),
                "k = {k}, threads = {threads}"
            );
        }
    }
    // The match table: `velocity` is matched by nothing, and dropped
    // nothing (no wire names it); `out` is heard.
    let project = load(&forms[2]);
    let planned = project.plan(&registry()).unwrap();
    let slot = &planned.slots[0];
    assert_eq!(slot.slot, "/synth");
    assert_eq!(slot.interface.from.as_deref(), Some("lib.voice"));
    let matched: Vec<(&str, Option<&str>)> = slot
        .matches
        .iter()
        .map(|m| (m.port.as_str(), m.content.as_deref()))
        .collect();
    assert_eq!(
        matched,
        [
            ("gate", Some("gate")),
            ("hz", Some("hz")),
            ("velocity", None),
            ("out", Some("out"))
        ]
    );
    assert!(slot.unheard.is_empty() && slot.dropped.is_empty());
    assert_eq!(
        project.library_interface_hashes()["lib.voice"],
        signal_lib::interface("voice").unwrap().hash()
    );
}

/// ADR 0037 test 1: a primitive in a slot, with `map` renames, a `false`
/// and a parameter set through the interface, plans as the explicit
/// instance with the renamed wires and value; the wire on the unmatched
/// port is left out.
#[test]
fn a_primitive_in_a_slot_plans_as_the_explicit_instance() {
    let host = |entry: &str, wires: &str| {
        format!(
            r#"schema_version = 1
[project]
name = "host"
[instances]
pitch = {{ module = "std.const", value = 0.25 }}
synth = {entry}
out = {{ module = "std.audio_out" }}
[wiring]
connections = [
{wires}]
"#
        )
    };
    let explicit = scratch("slot-prim-explicit");
    write(
        &explicit,
        &[(
            "project.toml",
            &host(
                r#"{ module = "std.gain", db = -6 }"#,
                "  { from = \"pitch.out\", to = \"synth.in\" },\n  { from = \"synth.out\", to = \"out.l\" },\n",
            ),
        )],
    );
    let slotted = scratch("slot-prim");
    write(
        &slotted,
        &[(
            "project.toml",
            &host(
                r#"{ slot = { inputs = { x = "audio", side = "audio" }, outputs = { y = "audio" }, parameters = { volume = {} } }, load = "std.gain", map = { x = "in", y = "out", volume = "db", side = false }, volume = -6 }"#,
                "  { from = \"pitch.out\", to = \"synth.x\" },\n  { from = \"pitch.out\", to = \"synth.side\" },\n  { from = \"synth.y\", to = \"out.l\" },\n",
            ),
        )],
    );
    assert_eq!(dump(&plan(&slotted)), dump(&plan(&explicit)));
    let planned = load(&slotted).plan(&registry()).unwrap();
    let slot = &planned.slots[0];
    assert_eq!(slot.dropped, ["pitch.out -> synth.side"]);
    let side = slot.matches.iter().find(|m| m.port == "side").unwrap();
    assert_eq!(side.reason.as_deref(), Some("`map` sets it to false"));
}

/// ADR 0037 test 1, §5: a project in a `lib.deck` slot plans as the plain
/// include under the slot's name, its seed scope included.
#[test]
fn a_project_in_a_slot_plans_as_the_include() {
    let dir = scratch("slot-project");
    let host = |entry: &str| {
        format!(
            r#"schema_version = 1
[project]
name = "host"
seed = 4
[instances]
deck = {entry}
out = {{ module = "std.audio_out" }}
[wiring]
connections = [ {{ from = "deck.l", to = "out.l" }}, {{ from = "deck.r", to = "out.r" }} ]
"#
        )
    };
    write(
        &dir,
        &[
            (
                "explicit/project.toml",
                &host(r#"{ project = "../noisy", seed = 8 }"#),
            ),
            (
                "slot/project.toml",
                &host(r#"{ slot = "lib.deck", load = "../noisy", seed = 8 }"#),
            ),
            ("noisy/project.toml", NOISY),
        ],
    );
    let explicit = plan(&dir.join("explicit"));
    let slotted = plan(&dir.join("slot"));
    assert_eq!(dump(&slotted), dump(&explicit));
    let planned = load(&dir.join("slot")).plan(&registry()).unwrap();
    let slot = &planned.slots[0];
    let matched: Vec<&str> = slot
        .matches
        .iter()
        .filter_map(|m| m.content.as_deref())
        .collect();
    assert_eq!(matched, ["l", "r"], "the default sink exports");
    assert!(load(&dir.join("slot")).includes()[0].slot);
}

/// ADR 0037 test 2: an empty slot plans as the host without it and its
/// wires; the receivers have no source (`is_connected` false); its wires
/// are still checked against its interface.
#[test]
fn an_empty_slot_is_valid_and_silent() {
    let empty = voice_host("slot-empty", r#"{ slot = "lib.voice" }"#, &[]);
    let dir = scratch("slot-none");
    let none = r#"schema_version = 1
[project]
name = "host"
sample_rate = 48000
[instances]
pitch = { module = "std.const", value = 220 }
gate = { module = "std.const", value = 1 }
out = { module = "std.audio_out" }
"#;
    write(&dir, &[("project.toml", none)]);
    let planned = plan(&empty);
    let without = plan(&dir);
    assert_eq!(dump(&planned), dump(&without));
    assert!(planned.sources[&"/out.l".parse::<PortAddress>().unwrap()].is_empty());
    let resolution = &load(&empty).plan(&registry()).unwrap().slots[0];
    assert!(resolution.load.is_none() && resolution.matches.is_empty());
    assert_eq!(resolution.dropped.len(), 4);

    let undeclared = fs::read_to_string(empty.join("project.toml"))
        .unwrap()
        .replace("to = \"synth.gate\"", "to = \"synth.trigger\"");
    fs::write(empty.join("project.toml"), &undeclared).unwrap();
    let found = problems(&empty);
    assert!(
        has(
            &found,
            &[
                "project.toml:13:",
                "/synth: `trigger` is not a port of the slot's interface (from `lib.voice`)"
            ]
        ),
        "{found:#?}"
    );
    let shape =
        r#"{ slot = { inputs = { hz = "events", gate = "gate" }, outputs = { out = "audio" } } }"#;
    let found = problems(&voice_host("slot-empty-shape", shape, &[]));
    assert!(
        has(
            &found,
            &[
                "project.toml:12:",
                "`hz` is declared events on the slot's interface; `pitch.out` is a signal"
            ]
        ),
        "{found:#?}"
    );
}

/// The UI's `graph` and `describe` content for a host with an include and
/// a slot build (phase 3 draws them; phase 1 only must not fail).
#[test]
fn structure_and_content_build_for_includes_and_slots() {
    let host = noisy_host("structure", "", false, 48_000);
    let project = load(&host);
    let registry = registry();
    let planned = project.plan(&registry).unwrap();
    let graph = project.structure(&planned.plan, &registry);
    assert!(graph["top"].is_object(), "{graph}");
    let content = project.content_json(&registry, 96_000);
    assert_eq!(content["includes"][0]["key"], "m");
    assert_eq!(
        content["includes"][0]["note"],
        "noisy is written for 48000 Hz and plays at 96000 Hz here"
    );
    let slotted = voice_host(
        "structure-slot",
        r#"{ slot = "lib.voice", load = "voice" }"#,
        &[],
    );
    let project = load(&slotted);
    let planned = project.plan(&registry).unwrap();
    project.structure(&planned.plan, &registry);
    let content = project.content_json(&registry, 48_000);
    assert_eq!(content["slots"][0]["slot"], "/synth");
    assert_eq!(content["slots"][0]["interface"]["from"], "lib.voice");
    assert!(
        load(&host.join("noisy"))
            .content_json(&registry, 48_000)
            .is_null()
    );
}

/// ADR 0037 §2: a composite's exports that name its slot's ports are
/// renamed through the match like wires; through an empty slot they are
/// left out, with the wires on them in the definition using the composite;
/// an export naming a port the interface lacks is an error.
#[test]
fn composite_exports_through_a_slot() {
    let host = |rack: &str, wired: bool| {
        let dir = scratch(if wired { "rack" } else { "rack-plain" });
        let wires = if wired {
            "  { from = \"tone.out\", to = \"rack.x\" },\n  { from = \"rack.y\", to = \"out.l\" },\n"
        } else {
            ""
        };
        let project = format!(
            "schema_version = 1\n[project]\nname = \"host\"\n[instances]\ntone = {{ module = \"std.sine_osc\" }}\nrack = {{ module = \"rack\" }}\nout = {{ module = \"std.audio_out\" }}\n[wiring]\nconnections = [\n{wires}]\n"
        );
        write(
            &dir,
            &[("project.toml", &project), ("composites/rack.toml", rack)],
        );
        dir
    };
    let rack = |fx: &str, exports: &str| {
        format!(
            "schema_version = 1\n[composite]\nname = \"rack\"\n[instances]\n{fx}\nkeep = {{ module = \"std.sine_osc\" }}\n[exports]\n{exports}"
        )
    };
    let slot = r#"fx = { slot = { inputs = { in = "audio" }, outputs = { out = "audio" } }, load = "std.gain" }"#;
    let exports = "inputs = { x = \"fx.in\" }\noutputs = { y = \"fx.out\" }\n";
    let slotted = plan(&host(&rack(slot, exports), true));
    let explicit = plan(&host(
        &rack("fx = { module = \"std.gain\" }", exports),
        true,
    ));
    assert_eq!(dump(&slotted), dump(&explicit));

    let empty = r#"fx = { slot = { inputs = { in = "audio" }, outputs = { out = "audio" } } }"#;
    let emptied = plan(&host(&rack(empty, exports), true));
    let without = plan(&host(&rack("", ""), false));
    assert_eq!(
        dump(&emptied),
        dump(&without),
        "exports and wires through the empty slot go"
    );

    let bad = "inputs = { x = \"fx.nope\" }\n";
    let found = problems(&host(&rack(slot, bad), false));
    assert!(
        has(
            &found,
            &[
                "composites/rack.toml:8:",
                "`nope` is not a port of the slot's interface"
            ]
        ),
        "{found:#?}"
    );
}

/// ADR 0035 §1: a `set` key naming a parameter the inner instance lacks is
/// an error at the key.
#[test]
fn an_unknown_set_parameter_is_located_at_its_key() {
    let host = noisy_host("set-unknown", ", set = { \"a.nope\" = 1 }", false, 48_000);
    let found = problems(&host);
    assert!(
        has(
            &found,
            &[
                "project.toml:9:34:",
                "`set` key `a.nope`: `a` of noisy has no parameter `nope`"
            ]
        ),
        "{found:#?}"
    );
}

/// ADR 0035 §2: an export of the sink's tap output (`out.l_out`) loads
/// alone, and included it is the tap's output.
#[test]
fn a_project_may_export_its_tap_outputs() {
    let dir = scratch("tap-exports");
    let inner = r#"schema_version = 1
[project]
name = "inner"
[instances]
osc = { module = "std.sine_osc" }
out = { module = "std.audio_out" }
[wiring]
connections = [ { from = "osc.out", to = "out.l" } ]
[exports]
outputs = { left = "out.l_out" }
"#;
    let host = r#"schema_version = 1
[project]
name = "host"
[instances]
i = { project = "inner" }
out = { module = "std.audio_out" }
[wiring]
connections = [ { from = "i.left", to = "out.l" } ]
"#;
    write(
        &dir,
        &[("project.toml", host), ("inner/project.toml", inner)],
    );
    plan(&dir.join("inner"));
    let hosted = plan(&dir);
    assert_eq!(
        hosted.sources[&"/out.l".parse::<PortAddress>().unwrap()][0]
            .from
            .as_str(),
        "/i/out.l_out"
    );
}

/// ADR 0035 §1: the instance keys are reserved as export names.
#[test]
fn reserved_keys_cannot_be_exported() {
    for name in ["seed", "set", "project", "slot", "load", "map", "module"] {
        let dir = scratch(&format!("reserved-{name}"));
        let project = format!(
            "schema_version = 1\n[project]\nname = \"x\"\n[instances]\nosc = {{ module = \"std.sine_osc\" }}\nout = {{ module = \"std.audio_out\" }}\n[exports]\nparameters = {{ {name} = \"osc.freq\" }}\n"
        );
        write(&dir, &[("project.toml", &project)]);
        let found = problems(&dir);
        assert!(
            has(
                &found,
                &[
                    "project.toml:8:",
                    &format!("cannot export a parameter named `{name}`")
                ]
            ),
            "{found:#?}"
        );
    }
}

/// ADR 0051 §5: `seed = "run"` on a slot loading a module makes it a scope
/// root inheriting the run's seed, so a noise moved into it draws what it
/// drew at the top (under the project's seed and another run seed alike);
/// on a slot loading a project, or a module instance, it is refused.
#[test]
fn a_slot_inheriting_the_run_s_seed_keeps_its_streams() {
    let top = scratch("seed-run-top");
    write(
        &top,
        &[(
            "project.toml",
            "schema_version = 1\n[project]\nname = \"top\"\nseed = 5\n[instances]\nn = { module = \"std.noise\" }\nout = { module = \"std.audio_out\" }\n[wiring]\nconnections = [\n  { from = \"n.out\", to = \"out.l\" },\n]\n",
        )],
    );
    let moved = scratch("seed-run-moved");
    write(
        &moved,
        &[
            (
                "project.toml",
                "schema_version = 1\n[project]\nname = \"moved\"\nseed = 5\n[instances]\nrack = { slot = { outputs = { out = {} } }, load = \"rack_inside\", seed = \"run\" }\nout = { module = \"std.audio_out\" }\n[wiring]\nconnections = [\n  { from = \"rack.out\", to = \"out.l\" },\n]\n",
            ),
            (
                "composites/rack_inside.toml",
                "schema_version = 1\n[composite]\nname = \"rack_inside\"\ninside_of = \"rack\"\n[instances]\nn = { module = \"std.noise\" }\n[exports]\noutputs = { out = \"n.out\" }\n",
            ),
        ],
    );
    for seed in [5, 77] {
        let a = capture(&plan(&top), (48_000, seed), 512, (64, 1), &["/n.out"]);
        let b = capture(
            &plan(&moved),
            (48_000, seed),
            512,
            (64, 1),
            &["/rack/n.out"],
        );
        assert_eq!(bits(&a[0]), bits(&b[0]), "run seed {seed}");
    }
    let refused = scratch("seed-run-refused");
    write(
        &refused,
        &[(
            "project.toml",
            "schema_version = 1\n[project]\nname = \"r\"\n[instances]\nn = { module = \"std.noise\", seed = \"run\" }\nout = { module = \"std.audio_out\" }\n",
        )],
    );
    assert!(
        has(
            &problems(&refused),
            &["`seed` applies to an included project or a slot"]
        ),
        "{:?}",
        problems(&refused)
    );
    let bad = scratch("seed-run-bad");
    write(
        &bad,
        &[(
            "project.toml",
            "schema_version = 1\n[project]\nname = \"r\"\n[instances]\ns = { slot = { outputs = { out = {} } }, seed = \"run\" }\nout = { module = \"std.audio_out\" }\n",
        )],
    );
    assert!(
        has(
            &problems(&bad),
            &["`seed = \"run\"` is a slot's that loads a module"]
        ),
        "{:?}",
        problems(&bad)
    );
}
