//! The composite a filled slot plans as: its voices, allocator and exports.

use std::collections::{BTreeMap, BTreeSet};

use signal_core::PortShape;
use signal_graph::{CompositeDef, ModulePort};

use super::contents::Resolved;
use super::interface::{Interface, Role, Voice};
use super::types::{shape_text, split};
use super::{ALLOCATED, ALLOCATOR, PACK, REDUCE, SLEEP_REST, UNPACK};
use crate::locate::{ContentSpans, DefSpans};

/// ADR 0037 §2: a composite's exports that name a slot's port, checked
/// against the slot's interface and renamed through its match like a wire;
/// a target on an unmatched port or an empty slot is left out, and an
/// export left with no target is dropped (recorded in `vanished`).
pub(super) fn exports(
    out: &mut Resolved,
    renames: &BTreeMap<&str, (bool, BTreeMap<String, String>)>,
    interfaces: &BTreeMap<&str, &Interface>,
    fed: &BTreeSet<(String, String)>,
    name: &str,
) {
    let file = out.spans.file;
    // The spans of the exports, by kind, in the definition's order.
    let mut spans: BTreeMap<(u8, String), Vec<(String, usize)>> = BTreeMap::new();
    for export in &out.spans.exports {
        let kind = match export.kind {
            crate::locate::ExportKind::Input => 0,
            crate::locate::ExportKind::Output => 1,
            crate::locate::ExportKind::Parameter => 2,
        };
        spans.insert(
            (kind, export.name.clone()),
            export
                .targets
                .iter()
                .map(|(t, s)| (t.clone(), s.start))
                .collect(),
        );
    }
    let slot_text = |slot: &str| {
        if name.is_empty() {
            format!("/{slot}")
        } else {
            format!("{name}/{slot}")
        }
    };
    let mut errors = Vec::new();
    // `Some(Some(new))`: renamed; `Some(None)`: left out; `None`: not on a slot.
    let mut fate = |kind: u8, export: &str, target: &str| -> Option<Option<String>> {
        let (slot, port) = split(target)?;
        let interface = interfaces.get(slot)?;
        let at = spans
            .get(&(kind, export.to_owned()))
            .and_then(|list| list.iter().find(|(t, _)| t == target))
            .map_or(0, |(_, at)| *at);
        let Some(declared) = interface.port(port) else {
            errors.push((
                file,
                at,
                format!(
                    "{}: `{port}` is not a port of the slot's interface",
                    slot_text(slot)
                ),
            ));
            return Some(None);
        };
        let fits = match kind {
            0 => declared.role != Role::Output,
            1 => declared.role == Role::Output,
            _ => declared.role == Role::Parameter,
        };
        if !fits {
            errors.push((
                file,
                at,
                format!(
                    "{}: export `{export}` names `{port}`, which the slot's interface declares {}",
                    slot_text(slot),
                    match declared.role {
                        Role::Input => "an input",
                        Role::Output => "an output",
                        Role::Parameter => "a parameter",
                    }
                ),
            ));
            return Some(None);
        }
        // ADR 0044 §2: an `each` port of a slot with voices, as a host wire.
        if fed.contains(&(slot.to_owned(), port.to_owned())) {
            errors.push((
                file,
                at,
                format!(
                    "{}: `{port}` is fed by the slot's allocator (`voice = \"each\"`, ADR 0044 §2); export `{export}` cannot reach it",
                    slot_text(slot)
                ),
            ));
            return Some(None);
        }
        let (loaded, matched) = renames.get(slot)?;
        if !loaded {
            return Some(None);
        }
        Some(matched.get(port).map(|target| format!("{slot}.{target}")))
    };
    let mut vanished = Vec::new();
    let mut fan = |kind: u8, export: &str, targets: &mut Vec<String>| {
        let mut kept = Vec::new();
        for target in targets.iter() {
            match fate(kind, export, target) {
                None => kept.push(target.clone()),
                Some(Some(renamed)) => kept.push(renamed),
                Some(None) => {}
            }
        }
        if kept.is_empty() && !targets.is_empty() {
            vanished.push(export.to_owned());
        }
        *targets = kept;
    };
    for export in &mut out.def.exports.inputs {
        fan(0, &export.name, &mut export.to);
    }
    for export in &mut out.def.exports.parameters {
        fan(2, &export.name, &mut export.to);
    }
    for export in &mut out.def.exports.outputs {
        let mut one = vec![export.from.clone()];
        fan(1, &export.name, &mut one);
        if let Some(from) = one.pop() {
            export.from = from;
        }
    }
    out.def
        .exports
        .inputs
        .retain(|e| !vanished.contains(&e.name));
    out.def
        .exports
        .parameters
        .retain(|e| !vanished.contains(&e.name));
    out.def
        .exports
        .outputs
        .retain(|e| !vanished.contains(&e.name));
    // The spans follow: renamed texts, dropped exports.
    for export in &mut out.spans.exports {
        let renamed: Option<Vec<String>> = match export.kind {
            crate::locate::ExportKind::Input => out
                .def
                .exports
                .inputs
                .iter()
                .find(|e| e.name == export.name)
                .map(|e| e.to.clone()),
            crate::locate::ExportKind::Parameter => out
                .def
                .exports
                .parameters
                .iter()
                .find(|e| e.name == export.name)
                .map(|e| e.to.clone()),
            crate::locate::ExportKind::Output => out
                .def
                .exports
                .outputs
                .iter()
                .find(|e| e.name == export.name)
                .map(|e| vec![e.from.clone()]),
        };
        if let Some(texts) = renamed {
            let spans: Vec<_> = export.targets.iter().map(|(_, s)| s.clone()).collect();
            export.targets = texts
                .into_iter()
                .zip(spans.into_iter().chain(std::iter::repeat(0..0)))
                .collect();
        }
    }
    out.spans.exports.retain(|e| !vanished.contains(&e.name));
    out.errors.extend(errors);
    out.vanished = vanished;
}

/// The content spans of the slot `name`.
pub(super) fn content_spans_of<'s>(spans: &'s DefSpans, name: &str) -> Option<&'s ContentSpans> {
    spans.contents.get(name)
}

/// ADR 0044 §5: the generated definition of the polyphonic slot `slot` of
/// the definition `host`: `poly:pad_rack/synth`, and `poly:/synth` at the
/// project root (`poly:project/…` would collide with a composite named
/// `project`, review of 8f01c59).
pub(super) fn poly_name(host: &str, slot: &str) -> String {
    format!("poly:{host}/{slot}")
}

/// ADR 0044 §2: a slot's `voice` fields checked, its errors at `voices`
/// (`poly`, with its offset) and its warnings at `load_at`; without
/// `voices`, only the warning for an `alloc` port that feeds nothing.
pub(super) fn check_roles(
    out: &mut Resolved,
    file: usize,
    slot_text: &str,
    interface: &Interface,
    poly: Option<(crate::model::VoicesSpec, usize)>,
    load_at: usize,
) {
    let Some((_, at)) = poly else {
        for port in interface
            .ports
            .iter()
            .filter(|p| p.voice == Some(Voice::Alloc))
        {
            out.warnings.push((
                file,
                load_at,
                format!(
                    "{slot_text}: `{}` feeds nothing: the slot has no voices",
                    port.name
                ),
            ));
        }
        return;
    };
    let mut error = |message: String| {
        out.errors
            .push((file, at, format!("{slot_text}: {message}")))
    };
    let mut allocs = 0;
    for port in &interface.ports {
        let name = &port.name;
        match (port.voice, port.role) {
            (Some(Voice::Each), Role::Input) => {
                if port.shape != PortShape::Signal {
                    error(format!(
                        "`{name}` is `each` and {}; an `each` input is a signal, one value per voice (a vector from the host is not yet built, ADR 0044 §2)",
                        shape_text(port.shape)
                    ));
                } else if !ALLOCATED.contains(&name.as_str()) {
                    error(format!(
                        "`{name}` is `each`, fed by the allocator's output of its name; the allocator outputs {}",
                        ALLOCATED.join(", ")
                    ));
                }
            }
            (Some(Voice::Each), _) => {
                error(format!("`{name}` is `each`; only an input may be"));
            }
            (Some(Voice::Alloc), Role::Input) => {
                allocs += 1;
                if port.shape != PortShape::Events {
                    error(format!(
                        "`{name}` is `alloc`; the allocator's input takes note events, so it is an events input"
                    ));
                } else if allocs == 2 {
                    error(format!(
                        "`{name}` is a second `alloc` port; the slot has one allocator"
                    ));
                }
            }
            (Some(Voice::Alloc), _) => {
                error(format!("`{name}` is `alloc`; only an events input may be"));
            }
            (Some(Voice::Sum), Role::Input) => {
                error(format!("`{name}` is `sum`; only an output may be"));
            }
            (Some(Voice::Shared), Role::Output) => {
                error(format!("`{name}` is `shared`; only an input may be"));
            }
            (_, Role::Output) if port.shape != PortShape::Signal => {
                error(format!(
                    "`{name}` is {}; a slot with `voices` sums signal outputs, and merging {} is not yet built (ADR 0044 §2)",
                    shape_text(port.shape),
                    if port.shape == PortShape::Events {
                        "events"
                    } else {
                        "vectors"
                    }
                ));
            }
            _ => {}
        }
    }
    let fed = interface
        .ports
        .iter()
        .any(|p| matches!(p.voice, Some(Voice::Each | Voice::Alloc)));
    if !fed {
        out.warnings.push((
            file,
            load_at,
            format!("{slot_text}: every voice gets the same inputs: the interface has no `each` and no `alloc` port"),
        ));
    }
    if let Some(from @ ("lib.voice" | "lib.instrument")) = interface.from.as_deref() {
        out.warnings.push((
            file,
            load_at,
            format!(
                "{slot_text}: a slot with `voices` from `{from}`; did you mean `lib.poly_voice`?"
            ),
        ));
    }
}

/// A polyphonic slot's generated composite (ADR 0044 §5), and the names
/// the host's wires on the slot's ports take.
pub(super) struct Generated {
    pub(super) def: CompositeDef,
    /// Slot port → the generated definition's export.
    pub(super) host: BTreeMap<String, String>,
    pub(super) problems: Vec<String>,
}

/// The composite `name` of `voices` copies of `content`: the allocator,
/// an unpack per matched `each` input, the voices, and a pack and a
/// reduce per matched output. Its exports carry the content's names, so the host's
/// values and wires on matched ports reach every voice as they reach a
/// mono slot's content; the `alloc` port exports under its own name.
pub(super) fn generate(
    name: &str,
    voices: crate::model::VoicesSpec,
    module: &str,
    interface: &Interface,
    matched: &BTreeMap<String, String>,
    content: &[ModulePort],
) -> Generated {
    use signal_graph::{ConnectionDef, InputExport, InstanceDef, OutputExport, ParameterExport};
    let n = voices.count;
    let voice = |e: u32, port: &str| format!("v{e}.{port}");
    let every = |port: &str| (0..n).map(|e| voice(e, port)).collect::<Vec<_>>();
    let wire = |from: String, to: String| ConnectionDef {
        from,
        to,
        scale: None,
    };
    let mut def = CompositeDef {
        name: name.to_owned(),
        ..CompositeDef::default()
    };
    let mut host = BTreeMap::new();
    let mut problems = Vec::new();
    def.instances.push(InstanceDef {
        name: "alloc".to_owned(),
        module: ALLOCATOR.to_owned(),
        parameters: BTreeMap::from([
            ("voices".to_owned(), f64::from(n)),
            ("legato".to_owned(), if voices.legato { 1.0 } else { 0.0 }),
        ]),
        scope: None,
    });
    for e in 0..n {
        def.instances.push(InstanceDef {
            name: format!("v{e}"),
            module: module.to_owned(),
            ..InstanceDef::default()
        });
    }
    let mut sums = Vec::new();
    for port in &interface.ports {
        if port.voice == Some(Voice::Alloc) {
            host.insert(port.name.clone(), port.name.clone());
            def.exports.inputs.push(InputExport {
                name: port.name.clone(),
                to: vec!["alloc.notes".to_owned()],
            });
            continue;
        }
        let Some(target) = matched.get(&port.name) else {
            continue;
        };
        match (port.role, port.voice) {
            (Role::Input, Some(Voice::Each)) => {
                let unpack = format!("each_{}", port.name);
                def.instances.push(InstanceDef {
                    name: unpack.clone(),
                    module: UNPACK.to_owned(),
                    ..InstanceDef::default()
                });
                def.connections
                    .push(wire(format!("alloc.{}", port.name), format!("{unpack}.in")));
                for e in 0..n {
                    def.connections
                        .push(wire(format!("{unpack}.e{e}"), voice(e, target)));
                }
            }
            (Role::Input, _) => {
                host.insert(port.name.clone(), target.clone());
                def.exports.inputs.push(InputExport {
                    name: target.clone(),
                    to: every(target),
                });
            }
            (Role::Output, _) => {
                // Several slot outputs may match one content output (mono
                // into `l` and `r`): one sum, both exported from it.
                host.insert(port.name.clone(), target.clone());
                if !sums.iter().any(|(_, t)| t == target) {
                    sums.push((port.name.clone(), target.clone()));
                }
            }
            (Role::Parameter, _) => {
                host.insert(port.name.clone(), target.clone());
                def.exports.parameters.push(ParameterExport {
                    name: target.clone(),
                    to: every(target),
                    range: None,
                    values: None,
                });
            }
        }
    }
    // The sums: `sum_<port>` is the last add, which the output exports;
    // the voices enter in index order, `((v0 + v1) + v2) + …` (ADR 0054: an
    // input takes one connection, so a chain, not a fan-in).
    for (port, target) in sums {
        // `pack_<port>` takes voice e on element e; `sum_<port>` folds the
        // elements in order, `((v0 + v1) + …)`, the unused ones +0. Both
        // survive every change of N: a removed voice's audio fades into
        // them, and its element then reads 0 (a chain of adds would hold a
        // removed add's sum of survivors during the removal fade).
        let pack = format!("pack_{port}");
        let sum = format!("sum_{port}");
        for (name, module) in [(&pack, PACK), (&sum, REDUCE)] {
            def.instances.push(InstanceDef {
                name: name.clone(),
                module: module.to_owned(),
                ..InstanceDef::default()
            });
        }
        for e in 0..n {
            def.connections
                .push(wire(voice(e, &target), format!("{pack}.e{e}")));
        }
        def.connections
            .push(wire(format!("{pack}.out"), format!("{sum}.in")));
        def.exports.outputs.push(OutputExport {
            name: target,
            from: format!("{sum}.sum"),
        });
    }
    // ADR 0044 §11: one sleep group per voice, driven by its element of
    // the allocator's `active`.
    if voices.sleep {
        def.instances.push(InstanceDef {
            name: "each_active".to_owned(),
            module: UNPACK.to_owned(),
            ..InstanceDef::default()
        });
        def.connections
            .push(wire("alloc.active".to_owned(), "each_active.in".to_owned()));
        for e in 0..n {
            def.sleep.push(signal_graph::SleepDef {
                members: format!("v{e}"),
                driver: format!("each_active.e{e}"),
                rest: SLEEP_REST,
            });
        }
    }
    // The content's parameters outside the interface, under their own
    // names, so `set` and live edits reach every voice.
    for parameter in content.iter().filter(|c| c.parameter) {
        if matched.values().any(|t| *t == parameter.name) {
            continue;
        }
        def.exports.parameters.push(ParameterExport {
            name: parameter.name.clone(),
            to: every(&parameter.name),
            range: None,
            values: None,
        });
    }
    let mut names = BTreeSet::new();
    let exported = def
        .exports
        .inputs
        .iter()
        .map(|e| &e.name)
        .chain(def.exports.outputs.iter().map(|e| &e.name))
        .chain(def.exports.parameters.iter().map(|e| &e.name));
    for export in exported {
        if !names.insert(export.clone()) {
            problems.push(format!(
                "`{export}` names both the allocator's input and a port or parameter of the content; rename the `alloc` port"
            ));
        }
    }
    Generated {
        def,
        host,
        problems,
    }
}

/// Whether a slot's content is a module (not a project).
pub(super) fn content_is_module(content: Option<&ContentSpans>) -> bool {
    content
        .and_then(|c| c.slot.as_ref())
        .and_then(|s| s.load.as_ref())
        .is_some_and(|(load, _)| !crate::is_project_path(load))
}
