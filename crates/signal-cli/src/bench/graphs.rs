//! The graphs and projects measured.

use std::fs;
use std::path::Path;

use serde_json::json;
use signal_core::{Direction, PortKind, PortShape, Registry};
use signal_graph::{CompositeDef, ConnectionDef, ExecutionPlan, Exports, InstanceDef, build_plan};
use signal_project::{Project, SourceFile};

use super::{INSTANCES, MAX_VOICES};
use crate::{Failure, print_stdout};

/// The kick project, as committed.
pub(super) const KICK: [(&str, &str); 3] = [
    (
        "project.toml",
        include_str!("../../../../projects/kick/project.toml"),
    ),
    (
        "composites/drums.toml",
        include_str!("../../../../projects/kick/composites/drums.toml"),
    ),
    (
        "composites/kick.toml",
        include_str!("../../../../projects/kick/composites/kick.toml"),
    ),
];

/// The kick project, as committed.
pub(super) fn kick_project() -> Result<Project, Failure> {
    Project::from_sources(
        KICK.iter()
            .map(|(path, text)| SourceFile {
                path: (*path).to_owned(),
                text: (*text).to_owned(),
            })
            .collect(),
    )
    .map_err(|d| Failure::Internal(format!("the kick project does not load: {d:?}")))
}

/// `--write-voices <N> <DIR>`: the kick voices ([`voices_graph`]) as a
/// project in `DIR`, its composites as committed, checked by loading and
/// planning it back.
pub(super) fn write_voices(
    args: &[String],
    registry: &Registry,
    json: bool,
) -> Result<(), Failure> {
    let [n, dir] = args else {
        return Err(Failure::Usage("--write-voices needs N and DIR".to_owned()));
    };
    let n: usize = match n.parse() {
        Ok(n) if (1..=MAX_VOICES).contains(&n) => n,
        _ => {
            return Err(Failure::Usage(format!(
                "--write-voices: N must be a whole number from 1 to {MAX_VOICES}, not {n}"
            )));
        }
    };
    let dir = Path::new(dir);
    if fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some()) {
        return Err(Failure::Usage(format!(
            "{} is not empty; the project is written into a new directory",
            dir.display()
        )));
    }
    let kick = kick_project()?;
    let mut root = voices_graph(&kick.root, n)?;
    // N voices sum to N times the kick: the sink's gain is divided by N so
    // the soak does not clip. Every instance still runs; the cost is the same.
    if let Some(out) = root.instances.iter_mut().find(|i| i.name == "out")
        && let Some(gain) = out.parameters.get_mut("gain")
    {
        *gain /= n as f64;
    }
    let name = format!("kick-voices-{n}");
    let text = project_text(&name, kick.sample_rate, kick.seed, n, &root)?;
    let io = |path: &Path, e: std::io::Error| Failure::Io(format!("{}: {e}", path.display()));
    fs::create_dir_all(dir.join("composites")).map_err(|e| io(dir, e))?;
    let project = dir.join("project.toml");
    fs::write(&project, text).map_err(|e| io(&project, e))?;
    for (path, text) in KICK.iter().filter(|(path, _)| *path != "project.toml") {
        let path = dir.join(path);
        fs::write(&path, text).map_err(|e| io(&path, e))?;
    }
    let written = Project::load(dir)
        .map_err(|e| Failure::Internal(format!("the written project does not load: {e}")))?;
    let planned = written
        .plan(registry)
        .map_err(|d| Failure::Internal(format!("the written project does not plan: {d:?}")))?;
    let instances = planned.plan.instances.len();
    if json {
        let output = json!({
            "project": dir.display().to_string(),
            "voices": n,
            "instances": instances,
        });
        print_stdout(&serde_json::to_string_pretty(&output).unwrap_or_default());
    } else {
        print_stdout(&format!(
            "wrote {} ({n} kick voices, {instances} primitive instances)",
            dir.display()
        ));
    }
    Ok(())
}

/// `root` as a `project.toml`: an inline table per instance, its module
/// first, and a line per connection.
pub(super) fn project_text(
    name: &str,
    sample_rate: u32,
    seed: u64,
    voices: usize,
    root: &CompositeDef,
) -> Result<String, Failure> {
    if root.exports != Exports::default() {
        return Err(Failure::Internal("the kick's root has exports".to_owned()));
    }
    let mut text = format!(
        "# The kick project with its `drums` composite duplicated {voices} times, the\n\
         # copies summed by a tree of 4-input `std.mix` (`signal bench --write-voices`).\n\
         # A generated soak load, not a product.\n\
         schema_version = 1\n\n\
         [project]\nname = {name:?}\nsample_rate = {sample_rate}\nseed = {seed}\n\n\
         [instances]\n"
    );
    for i in &root.instances {
        let parameters: String = i
            .parameters
            .iter()
            .map(|(key, value)| format!(", {key} = {value}"))
            .collect();
        text.push_str(&format!(
            "{} = {{ module = {:?}{parameters} }}\n",
            i.name, i.module
        ));
    }
    text.push_str("\n[wiring]\nconnections = [\n");
    for c in &root.connections {
        let scale = c
            .scale
            .map(|s| format!(", scale = {s}"))
            .unwrap_or_default();
        text.push_str(&format!(
            "  {{ from = {:?}, to = {:?}{scale} }},\n",
            c.from, c.to
        ));
    }
    text.push_str("]\n");
    Ok(text)
}

pub(super) fn plan_of(
    root: &CompositeDef,
    composites: &[CompositeDef],
    registry: &Registry,
) -> Result<ExecutionPlan, Failure> {
    build_plan(root, composites, registry, 0).map_err(|errors| {
        let messages: Vec<String> = errors.iter().map(ToString::to_string).collect();
        Failure::Internal(format!("a bench graph is invalid: {}", messages.join("; ")))
    })
}

fn instance(name: &str, module: &str, parameters: &[(&str, f64)]) -> InstanceDef {
    InstanceDef {
        name: name.to_owned(),
        module: module.to_owned(),
        parameters: parameters
            .iter()
            .map(|(k, v)| ((*k).to_owned(), *v))
            .collect(),
        scope: None,
    }
}

fn connection(from: &str, to: &str, scale: Option<f64>) -> ConnectionDef {
    ConnectionDef {
        from: from.to_owned(),
        to: to.to_owned(),
        scale,
    }
}

/// The inputs every primitive is fed: a 440 Hz band-limited saw, a 2 Hz LFO as
/// a gate, and a 132 bpm transport with ghost notes, as the kick project's.
pub(super) fn stimulus_graph() -> CompositeDef {
    CompositeDef {
        instances: vec![
            instance("saw", "std.osc", &[]),
            instance("gate", "std.lfo", &[("freq_hz", 2.0)]),
            instance(
                "transport",
                "std.transport",
                &[("bpm", 132.0), ("ghost_probability", 0.15)],
            ),
            // The beats and the ghost notes on one output (ADR 0054: events meet in a merge).
            instance("beats", "std.merge", &[]),
        ],
        connections: vec![
            connection("transport.beat", "beats.a", None),
            connection("transport.ghost", "beats.b", None),
        ],
        ..CompositeDef::default()
    }
}

/// The stimulus and [`INSTANCES`] instances of `type_name`, each input fed by
/// it: signals by the saw (phase inputs scaled to 0.05 cycles), gates by the
/// LFO, the first event input by the beats and ghost notes (merged), any other by the
/// accents, a `std.count` reading (the event bridge of the visual-rate
/// types, M2.8-7) by one counter of the beats, and any other vector of N by
/// one `std.pack<N>` of the saw, both shared by the instances; the second of
/// two exclusive inputs is left unconnected (ADR 0033).
/// Outputs are left open; every instance runs regardless.
pub(super) fn primitive_graph(
    registry: &Registry,
    type_name: &str,
    parameters: &[(&str, f64)],
) -> Result<CompositeDef, Failure> {
    let descriptor = registry
        .iter()
        .find(|t| t.descriptor.type_name == type_name)
        .map(|t| t.descriptor)
        .ok_or_else(|| Failure::Internal(format!("{type_name} is not registered")))?;
    let mut graph = stimulus_graph();
    let window = PortShape::Vector(signal_std::BRIDGE_ROWS as u32);
    if descriptor
        .ports
        .iter()
        .any(|p| p.direction == Direction::In && p.shape == window)
    {
        graph.instances.push(instance("bridge", "std.count", &[]));
        graph
            .connections
            .push(connection("transport.beat", "bridge.in", None));
    }
    // Any other vector input (the M2.10-2 vector types) is fed by one
    // `std.pack<N>` of the saw, shared by the instances.
    let mut widths: Vec<u32> = descriptor
        .ports
        .iter()
        .filter(|p| p.direction == Direction::In && p.shape != window)
        .filter_map(|p| match p.shape {
            PortShape::Vector(n) => Some(n),
            _ => None,
        })
        .collect();
    widths.sort_unstable();
    widths.dedup();
    for n in &widths {
        let pack = format!("pack{n}");
        graph
            .instances
            .push(instance(&pack, &format!("std.pack{n}"), &[]));
        for e in 0..*n {
            graph
                .connections
                .push(connection("saw.out", &format!("{pack}.e{e}"), None));
        }
    }
    for i in 0..INSTANCES {
        let name = format!("p{i}");
        graph.instances.push(instance(&name, type_name, parameters));
        let mut events = 0;
        // Of two exclusive inputs (ADR 0033: a sequencer's `tick` and
        // `follow`) only the first is fed, as a plan may connect only one.
        let skipped: Vec<&str> = registry
            .exclusive_pairs(type_name)
            .map(|(_, second)| second)
            .collect();
        for port in descriptor
            .ports
            .iter()
            .filter(|p| p.direction == Direction::In && !skipped.contains(&p.name))
        {
            let to = format!("{name}.{}", port.name);
            let sources: &[(&str, Option<f64>)] = match (port.shape, port.kind) {
                (PortShape::Signal, PortKind::Phase) => &[("saw.out", Some(0.05))],
                (PortShape::Signal, PortKind::Gate) => &[("gate.out", None)],
                (PortShape::Signal, _) => &[("saw.out", None)],
                (shape, _) if shape == window => &[("bridge.window", None)],
                (PortShape::Vector(n), _) => {
                    let from = format!("pack{n}.out");
                    graph.connections.push(connection(&from, &to, None));
                    continue;
                }
                (PortShape::Events, _) => {
                    events += 1;
                    if events == 1 {
                        &[("beats.out", None)]
                    } else {
                        &[("transport.accent", None)]
                    }
                }
                (shape, _) => {
                    return Err(Failure::Internal(format!(
                        "{to}: the bench cannot feed a {shape:?} input"
                    )));
                }
            };
            for (from, scale) in sources {
                graph.connections.push(connection(from, &to, *scale));
            }
        }
    }
    Ok(graph)
}

/// The kick project's root with its `drums` instance duplicated `n` times
/// (every connection to and from it repeated), the copies' outputs summed by
/// a tree of 4-input `std.mix` into the sink.
pub(super) fn voices_graph(kick: &CompositeDef, n: usize) -> Result<CompositeDef, Failure> {
    let drums = kick
        .instances
        .iter()
        .find(|i| i.name == "drums")
        .ok_or_else(|| Failure::Internal("the kick project has no `drums`".to_owned()))?;
    let mut root = CompositeDef {
        seed: None,
        name: kick.name.clone(),
        instances: kick
            .instances
            .iter()
            .filter(|i| i.name != "drums")
            .cloned()
            .collect(),
        connections: Vec::new(),
        exports: kick.exports.clone(),
        sleep: Vec::new(),
    };
    let mut outputs = Vec::new();
    for i in 0..n {
        let name = format!("drums_{i}");
        root.instances.push(InstanceDef {
            name: name.clone(),
            ..drums.clone()
        });
        outputs.push(format!("{name}.out"));
    }
    let mut sink_inputs = Vec::new();
    for c in &kick.connections {
        match (c.from.split_once('.'), c.to.split_once('.')) {
            (Some(("drums", _)), Some((_, _))) => sink_inputs.push(c.to.clone()),
            (_, Some(("drums", port))) => {
                for i in 0..n {
                    root.connections.push(connection(
                        &c.from,
                        &format!("drums_{i}.{port}"),
                        c.scale,
                    ));
                }
            }
            _ => root.connections.push(c.clone()),
        }
    }
    // At least one mixer, then one level per factor of 4.
    let mut level = 0;
    loop {
        let mut next = Vec::new();
        for (j, group) in outputs.chunks(4).enumerate() {
            let name = format!("mix_{level}_{j}");
            root.instances.push(instance(&name, "std.mix", &[]));
            for (input, from) in ["a", "b", "c", "d"].iter().zip(group) {
                root.connections
                    .push(connection(from, &format!("{name}.{input}"), None));
            }
            next.push(format!("{name}.out"));
        }
        outputs = next;
        level += 1;
        if outputs.len() <= 1 {
            break;
        }
    }
    for to in sink_inputs {
        for from in &outputs {
            root.connections.push(connection(from, &to, None));
        }
    }
    Ok(root)
}
