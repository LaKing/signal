//! The panel built from a project and its plan.

use std::collections::BTreeMap;

use signal_core::{
    InstanceAddress, ParameterDescriptor, PortAddress, PortShape, Registry, Snap, ValueLabel,
    snap_value,
};
use signal_graph::{CompositeDef, ExecutionPlan};
use signal_project::Project;

use super::{Instance, Panel, ParameterView, Row, SlotPort, stepped};

/// ADR 0044 §7: what the port `port` of the poly slot `name` (loading
/// `module`, `content` its matched name) reaches in the plan: an output its
/// sum (`/<name>/sum_<port>.sum`), the `alloc` port the allocator's input
/// (`/<name>/alloc.notes`), any other input the first voice's port.
fn poly_port(
    with_content: &BTreeMap<&str, &CompositeDef>,
    registry: &Registry,
    name: &str,
    module: &str,
    port: &signal_project::InterfacePort,
    content: Option<&str>,
) -> SlotPort {
    let at = |text: String| match text.parse::<PortAddress>() {
        Ok(port) => SlotPort::Port(port),
        Err(error) => SlotPort::Inactive(error.to_string()),
    };
    if port.voice == Some(signal_project::Voice::Alloc) {
        return at(format!("/{name}/alloc.notes"));
    }
    let Some(content) = content else {
        return SlotPort::Inactive("unmatched".to_owned());
    };
    if port.role == signal_project::Role::Output {
        return at(format!("/{name}/sum_{}.sum", port.name));
    }
    let Ok(voice) = format!("/{name}/v0").parse::<InstanceAddress>() else {
        return SlotPort::Inactive(format!("/{name} has no voice"));
    };
    match port_behind(with_content, registry, &voice, module, content, false, 0) {
        Some(port) => SlotPort::Port(port),
        None => SlotPort::Inactive(format!("`{content}` reaches no port of the plan")),
    }
}

/// The plan port that `port` (an input, or an output when `output`) of an
/// instance of `module` at `address` reaches: itself for a primitive, else
/// through the composite's export (an input's first target), recursively.
fn port_behind(
    composites: &BTreeMap<&str, &CompositeDef>,
    registry: &Registry,
    address: &InstanceAddress,
    module: &str,
    port: &str,
    output: bool,
    depth: usize,
) -> Option<PortAddress> {
    if registry.get(module).is_some() {
        return PortAddress::new(address, port).ok();
    }
    if depth > 64 {
        return None;
    }
    let def = composites.get(module)?;
    let target = if output {
        def.exports
            .outputs
            .iter()
            .find(|e| e.name == port)
            .map(|e| e.from.clone())?
    } else {
        def.exports
            .inputs
            .iter()
            .find(|e| e.name == port)
            .and_then(|e| e.to.first().cloned())?
    };
    let (name, inner) = target.split_once('.')?;
    let instance = def.instances.iter().find(|i| i.name == name)?;
    let child = address.child(name).ok()?;
    port_behind(
        composites,
        registry,
        &child,
        &instance.module,
        inner,
        output,
        depth + 1,
    )
}

impl Panel {
    /// The panel of `project`, planned with `registry`; empty when it does
    /// not plan.
    pub fn new(project: &Project, registry: &Registry) -> Panel {
        let Ok(planned) = project.plan(registry) else {
            return Panel::default();
        };
        let plan = &planned.plan;
        // The project's composites and the library's it uses (`lib.<name>`,
        // ADR 0027 §4): a library composite's exported parameters are
        // controls as a project composite's are (ADR 0033: a panel plays
        // `lib.transport`).
        let composites: BTreeMap<&str, &CompositeDef> = project
            .composites
            .iter()
            .chain(project.library.iter().map(|l| &l.def))
            .map(|c| (c.name.as_str(), c))
            .collect();
        // ADR 0037 §7: a loaded slot's controls are its interface's
        // parameters that match the content's (written on the slot's entry,
        // by the interface's names); the content's other parameters are
        // `set`'s, which the panel does not write yet.
        // ADR 0035 §10: an include's root too, whose exported parameters
        // are controls on its entry and whose top-level instances' are
        // overrides in its `set`.
        let includes = project
            .root
            .instances
            .iter()
            .any(|i| signal_project::is_included_root(&i.module));
        let content_defs = if planned.slots.is_empty() && !includes {
            Vec::new()
        } else {
            project.content_definitions(registry)
        };
        let mut with_content = composites.clone();
        for def in &content_defs {
            with_content.entry(def.name.as_str()).or_insert(def);
        }
        let slots: BTreeMap<&str, &signal_project::SlotResolution> = planned
            .slots
            .iter()
            .filter_map(|r| Some((r.slot.strip_prefix('/')?, r)))
            .filter(|(name, _)| !name.contains('/'))
            .collect();
        // One instance's rows: `key` its control key (`echo`; `synth/vcf`
        // for an own inside's instance, ADR 0046 §4), `excluded` the names
        // left out of snapshots (`None`: none go into them).
        let rows_of = |def: &signal_graph::InstanceDef,
                       key: &str,
                       address: &InstanceAddress,
                       excluded: Option<&std::collections::BTreeSet<String>>,
                       slot: Option<&&signal_project::SlotResolution>|
         -> Instance {
            let mut instance = Instance {
                name: key.to_owned(),
                module: def.module.clone(),
                order: Vec::new(),
                parameters: Vec::new(),
                inner: Vec::new(),
            };
            let names: Vec<String> =
                match (registry.get(&def.module), with_content.get(&*def.module)) {
                    _ if slot.is_some() => slot
                        .map(|r| {
                            r.matches
                                .iter()
                                .filter(|m| m.role == signal_project::Role::Parameter)
                                .filter(|m| m.content.is_some())
                                .map(|m| m.port.clone())
                                .collect()
                        })
                        .unwrap_or_default(),
                    (Some(module), _) => module
                        .descriptor
                        .parameters
                        .iter()
                        .map(|p| p.name.to_owned())
                        .collect(),
                    (None, Some(composite)) => composite
                        .exports
                        .parameters
                        .iter()
                        .map(|e| e.name.clone())
                        .collect(),
                    (None, None) => Vec::new(),
                };
            for name in &names {
                // A slot's parameter reaches the content's matched one.
                let content = slot
                    .and_then(|r| r.matches.iter().find(|m| m.port == *name))
                    .and_then(|m| m.content.clone())
                    .unwrap_or_else(|| name.clone());
                // ADR 0044 §6: a poly slot's parameter is every voice's
                // (`/pad/v0` … `/pad/v<N-1>`), shared.
                let targets = match slot.and_then(|r| r.voices.as_ref()) {
                    Some(voices) => (0..voices.count)
                        .filter_map(|e| format!("{address}/v{e}").parse::<InstanceAddress>().ok())
                        .flat_map(|voice| {
                            resolve(&with_content, registry, &voice, &def.module, &content)
                        })
                        .collect(),
                    None => resolve(&with_content, registry, address, &def.module, &content),
                };
                let Some((_, first, inner_value, _)) = targets.first() else {
                    continue;
                };
                let (min, max) = targets.iter().fold((f64::MIN, f64::MAX), |(lo, hi), t| {
                    (lo.max(t.1.range.min), hi.min(t.1.range.max))
                });
                // ADR 0043: the value set every target shares, if any, read
                // as positive when every target reads it so.
                let values = targets
                    .first()
                    .and_then(|t| t.3.clone())
                    .filter(|first| targets.iter().all(|t| t.3.as_ref() == Some(first)));
                let snap = if targets.iter().all(|t| t.1.snap == Snap::Positive) {
                    Snap::Positive
                } else {
                    Snap::Nearest
                };
                let default = inner_value.unwrap_or(first.default);
                let file = def.parameters.get(name).copied();
                // ADR 0042, 0043: a file value outside the range or value set
                // plays corrected, as the plan has it (the plan's warning
                // says so); the row's base is what plays.
                let played = file.map(|written| {
                    let clamped = if min <= max {
                        written.max(min).min(max)
                    } else {
                        written
                    };
                    match &values {
                        Some(set) => snap_to(set, snap, clamped),
                        None => clamped,
                    }
                });
                let ports: Vec<PortAddress> = targets.iter().map(|t| t.0.clone()).collect();
                let defaults = targets.iter().map(|t| t.2.unwrap_or(t.1.default)).collect();
                // ADR 0043: stepped exactly when it has a value set.
                let is_stepped = values.is_some();
                instance.parameters.push(Row {
                    view: ParameterView {
                        name: name.clone(),
                        unit: first.unit,
                        min,
                        max,
                        default,
                        base: played.unwrap_or(default),
                        in_file: file.is_some(),
                        effective: None,
                        modulated: ports.iter().any(|p| modulated(plan, p)),
                        editable: true,
                        in_snapshots: excluded.is_some_and(|e| !e.contains(name)),
                        values,
                        snap,
                    },
                    ports,
                    defaults,
                    stepped: is_stepped,
                    written: file,
                });
            }
            instance.order = names;
            instance
        };
        let mut instances = Vec::new();
        for def in &project.root.instances {
            let excluded = project.snapshot_excluded(&def.name);
            let Ok(address) = format!("/{}", def.name).parse::<InstanceAddress>() else {
                continue;
            };
            let slot = slots.get(def.name.as_str());
            let mut instance = rows_of(def, &def.name, &address, Some(&excluded), slot);
            // ADR 0046 §4 (phase 2): an own inside's instances are controls
            // of their own (`/synth/vcf.cutoff`), written into its file; the
            // read-only rows would show them twice.
            let own = slot
                .and_then(|_| signal_project::own_inside_of(&project.files, &def.name))
                .and_then(|name| composites.get(name.as_str()).copied());
            // ADR 0035 §10: an include's top-level instances, overrides in
            // the entry's `set` (`/studio/transport.bpm`); a parameter an
            // export reaches is the export's control.
            if signal_project::is_included_root(&def.module)
                && let Some(root) = with_content.get(def.module.as_str()).copied()
            {
                instances.push(instance);
                let exported: std::collections::BTreeSet<&str> = root
                    .exports
                    .parameters
                    .iter()
                    .flat_map(|e| e.to.iter().map(String::as_str))
                    .collect();
                for inner_def in &root.instances {
                    let Ok(inner_address) = address.child(&inner_def.name) else {
                        continue;
                    };
                    let key = format!("{}/{}", def.name, inner_def.name);
                    let mut rows = rows_of(inner_def, &key, &inner_address, None, None);
                    rows.parameters.retain(|r| {
                        !exported.contains(format!("{}.{}", inner_def.name, r.view.name).as_str())
                    });
                    if !rows.parameters.is_empty() {
                        instances.push(rows);
                    }
                }
                continue;
            }
            if let Some(inside) = own {
                instances.push(instance);
                for inner_def in &inside.instances {
                    let Ok(inner_address) = address.child(&inner_def.name) else {
                        continue;
                    };
                    let key = format!("{}/{}", def.name, inner_def.name);
                    // Not in snapshots: ADR 0041's `snapshot_exclude` names
                    // top-level parameters only.
                    instances.push(rows_of(inner_def, &key, &inner_address, None, None));
                }
                continue;
            }
            if registry.get(&def.module).is_none() {
                instance.inner = inner(plan, &address);
            }
            instances.push(instance);
        }
        let mut slot_ports = BTreeMap::new();
        for (name, resolution) in &slots {
            let module = project
                .root
                .instances
                .iter()
                .find(|i| i.name == *name)
                .map(|i| i.module.as_str());
            let Ok(address) = format!("/{name}").parse::<InstanceAddress>() else {
                continue;
            };
            for port in &resolution.interface.ports {
                if port.role == signal_project::Role::Parameter {
                    continue;
                }
                let output = port.role == signal_project::Role::Output;
                let found = resolution.matches.iter().find(|m| m.port == port.name);
                // ADR 0044 §7: a poly slot's ports are its generated
                // composite's: an output its sum, the `alloc` port the
                // allocator's input, an input the first voice's.
                if let (Some(voices), Some(module)) = (&resolution.voices, module) {
                    let reached = poly_port(
                        &with_content,
                        registry,
                        name,
                        module,
                        port,
                        found.and_then(|m| m.content.as_deref()),
                    );
                    slot_ports.insert(format!("/{name}.{}", port.name), reached);
                    // Each voice's output, for the slot card's per-voice meters.
                    if output && let Some(content) = found.and_then(|m| m.content.as_deref()) {
                        for e in 0..voices.count {
                            let Ok(voice) = format!("/{name}/v{e}").parse::<InstanceAddress>()
                            else {
                                continue;
                            };
                            let reached = match port_behind(
                                &with_content,
                                registry,
                                &voice,
                                module,
                                content,
                                true,
                                0,
                            ) {
                                Some(port) => SlotPort::Port(port),
                                None => SlotPort::Inactive(format!(
                                    "`{content}` reaches no port of the plan"
                                )),
                            };
                            slot_ports.insert(format!("/{name}/v{e}.{}", port.name), reached);
                        }
                    }
                    continue;
                }
                let reached = match (module, found.and_then(|m| m.content.as_deref())) {
                    (None, _) => SlotPort::Inactive(format!("/{name} is empty")),
                    (Some(_), None) => SlotPort::Inactive(
                        found
                            .and_then(|m| m.reason.clone())
                            .unwrap_or_else(|| "unmatched".to_owned()),
                    ),
                    (Some(module), Some(content)) => {
                        match port_behind(
                            &with_content,
                            registry,
                            &address,
                            module,
                            content,
                            output,
                            0,
                        ) {
                            Some(port) => SlotPort::Port(port),
                            None => SlotPort::Inactive(format!(
                                "`{content}` reaches no port of the plan"
                            )),
                        }
                    }
                };
                slot_ports.insert(format!("/{name}.{}", port.name), reached);
            }
        }
        let mut slot_interfaces = BTreeMap::new();
        let mut part_roots = BTreeMap::new();
        let mut slot_templates = BTreeMap::new();
        let mut allocators = Vec::new();
        for resolution in planned.slots.iter().filter(|r| r.voices.is_some()) {
            if let Some(name) = resolution.slot.strip_prefix('/') {
                allocators.push(format!("/{name}/alloc"));
            } else if let Some((composite, slot)) = resolution.slot.split_once('/') {
                for path in project.instances_of(composite) {
                    allocators.push(format!("{path}/{slot}/alloc"));
                }
            }
        }
        for resolution in &planned.slots {
            let names: Vec<String> = resolution
                .interface
                .ports
                .iter()
                .map(|p| p.name.clone())
                .collect();
            slot_interfaces.insert(resolution.slot.clone(), names);
            let key = match resolution.slot.strip_prefix('/') {
                Some(name) => name.to_owned(),
                None => resolution.slot.replacen('/', ".", 1),
            };
            if let Some(from) = &resolution.interface.from
                && !from.starts_with(signal_core::LIBRARY_PREFIX)
            {
                slot_templates.insert(key, from.clone());
            }
            if let Some(name) = resolution.slot.strip_prefix('/') {
                if !name.contains('/') {
                    part_roots.insert(name.to_owned(), vec![resolution.slot.clone()]);
                }
            } else if let Some((composite, slot)) = resolution.slot.split_once('/') {
                let roots = project
                    .instances_of(composite)
                    .into_iter()
                    .map(|path| format!("{path}/{slot}"))
                    .collect();
                part_roots.insert(format!("{composite}.{slot}"), roots);
            }
        }
        Panel {
            instances,
            patterns: project
                .patterns()
                .map(|(name, kind)| (name.to_owned(), kind))
                .collect(),
            include_patterns: project
                .includes()
                .into_iter()
                .filter(|i| !i.slot && !i.key.contains('.'))
                .map(|i| {
                    let patterns = project.include_patterns(&i.key);
                    (i.key, patterns)
                })
                .collect(),
            drags: BTreeMap::new(),
            corrected: planned.corrected.clone(),
            slot_ports,
            slots: slots.keys().map(|n| (*n).to_owned()).collect(),
            slot_interfaces,
            part_roots,
            slot_templates,
            allocators,
        }
    }
}

/// Whether a signal connection modulates `port` in `plan`.
pub(super) fn modulated(plan: &ExecutionPlan, port: &PortAddress) -> bool {
    plan.sources
        .get(port)
        .is_some_and(|s| s.iter().any(|s| s.shape == PortShape::Signal))
}

/// The primitive parameters `parameter` of the instance at `address` (of
/// `module`) sets, each with its descriptor and the value set for it inside
/// the composites on the way (the innermost file's value, overridden by
/// each enclosing composite's; `None` when only the default applies).
fn resolve(
    composites: &BTreeMap<&str, &CompositeDef>,
    registry: &Registry,
    address: &InstanceAddress,
    module: &str,
    parameter: &str,
) -> Vec<Resolved> {
    if let Some(module) = registry.get(module) {
        let descriptor = module
            .descriptor
            .parameters
            .iter()
            .find(|p| p.name == parameter);
        return match (descriptor, PortAddress::new(address, parameter)) {
            (Some(d), Ok(port)) => vec![(port, *d, None, descriptor_values(d))],
            _ => Vec::new(),
        };
    }
    let Some(composite) = composites.get(module) else {
        return Vec::new();
    };
    let Some(export) = composite
        .exports
        .parameters
        .iter()
        .find(|e| e.name == parameter)
    else {
        return Vec::new();
    };
    let mut targets = Vec::new();
    for to in &export.to {
        let Some((name, inner)) = to.split_once('.') else {
            continue;
        };
        let Some(def) = composite.instances.iter().find(|i| i.name == name) else {
            continue;
        };
        let Ok(child) = address.child(name) else {
            continue;
        };
        let set = def.parameters.get(inner).copied();
        for mut target in resolve(composites, registry, &child, &def.module, inner) {
            target.2 = set.or(target.2);
            // ADR 0042: the export's own range, inside every target's (the
            // plan refuses one that is not), is the control's.
            if let Some(range) = export.range {
                target.1.range = range;
            }
            // ADR 0043: and its own value set (each value allowed by every
            // target), else the target's, kept to its own range (as the plan).
            if let Some(values) = &export.values {
                target.3 = Some(values.iter().map(|v| (v.value, v.label.clone())).collect());
            } else if let (Some(range), Some(set)) = (export.range, &mut target.3) {
                set.retain(|(v, _)| range.min <= *v && *v <= range.max);
            }
            targets.push(target);
        }
    }
    targets
}

/// A resolved primitive parameter of a control: its port, its descriptor
/// (with an export's own range), the value a composite sets on it, and its
/// value set (an export's own, else the descriptor's).
pub(super) type Resolved = (
    PortAddress,
    ParameterDescriptor,
    Option<f64>,
    Option<Vec<(f64, String)>>,
);

/// A descriptor's value set as the panel keeps it (ADR 0043).
fn descriptor_values(p: &ParameterDescriptor) -> Option<Vec<(f64, String)>> {
    p.values.map(|values| {
        values
            .iter()
            .map(|v| (v.value, v.label.to_owned()))
            .collect()
    })
}

/// `value` as one of `values` read by `snap` (ADR 0043,
/// [`signal_core::snap_value`]: the rule the modules' `process` reads it
/// by); `value` itself for an empty set.
pub fn snap_to(values: &[(f64, String)], snap: Snap, value: f64) -> f64 {
    let entries: Vec<ValueLabel> = values
        .iter()
        .map(|(v, _)| ValueLabel {
            value: *v,
            label: "",
        })
        .collect();
    snap_value(&entries, snap, value)
}

/// The parameters of the primitives inside the composite instance at
/// `address`, read-only, with their initial bases from `plan`.
pub(super) fn inner(plan: &ExecutionPlan, address: &InstanceAddress) -> Vec<Row> {
    let prefix = format!("{}/", address.as_str());
    let mut rows = Vec::new();
    for instance in &plan.instances {
        let Some(path) = instance.address.as_str().strip_prefix(&prefix) else {
            continue;
        };
        for p in instance.descriptor.parameters {
            let Ok(port) = PortAddress::new(&instance.address, p.name) else {
                continue;
            };
            let base = instance
                .parameters
                .get(p.name)
                .copied()
                .unwrap_or(p.default);
            rows.push(Row {
                view: ParameterView {
                    name: format!("{path}.{}", p.name),
                    unit: p.unit,
                    min: p.range.min,
                    max: p.range.max,
                    default: p.default,
                    base,
                    in_file: false,
                    effective: None,
                    modulated: modulated(plan, &port),
                    editable: false,
                    in_snapshots: false,
                    values: descriptor_values(p),
                    snap: p.snap,
                },
                ports: vec![port],
                defaults: vec![p.default],
                stepped: stepped(p),
                written: None,
            });
        }
    }
    rows
}
