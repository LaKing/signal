//! One file's definition: its instances, wiring and exports.

use std::collections::BTreeMap;

use signal_graph::{
    CompositeDef, ConnectionDef, Exports, InputExport, InstanceDef, OutputExport, ParameterExport,
};
use toml::Spanned;

use super::files_out::{device_slot, is_project_path};

use super::locate::{ConnectionSpans, DefSpans, ExportKind, ExportSpans, InstanceSpans, Span};
use super::model::{ExportTargets, Instances, Targets, Wiring};

use super::{locate, model, slot};

/// A graph definition and its spans from the parsed tables of `file`, and
/// the problems found in its instances' project and slot keys (offsets in
/// `file`). `templates` are the project's interface templates.
pub(super) fn definition(
    file: usize,
    name: String,
    name_span: Span,
    instances: Option<Spanned<Instances>>,
    wiring: Wiring,
    exports: model::ExportsSection,
    templates: &BTreeMap<String, slot::Interface>,
) -> (CompositeDef, DefSpans, Vec<slot::Problem>) {
    let mut problems = Vec::new();
    let root = name.is_empty();
    let mut spans = DefSpans {
        file,
        devices: BTreeMap::new(),
        name: name_span,
        instances_table: instances.as_ref().map(Spanned::span),
        instances: BTreeMap::new(),
        connections: Vec::new(),
        exports: Vec::new(),
        category: None,
        description: None,
        inside_of: None,
        contents: BTreeMap::new(),
    };
    let mut def = CompositeDef {
        name,
        ..CompositeDef::default()
    };

    for (key, entry) in instances.map(Spanned::into_inner).unwrap_or_default() {
        let key_span = key.span();
        let instance = key.into_inner();
        let entry_span = entry.span();
        let entry = entry.into_inner();
        let gpu = entry.gpu.map(|g| (g.get_ref().clone(), g.span()));
        let pattern = entry.pattern.map(|p| (p.get_ref().clone(), p.span()));
        let mut snapshot_exclude: Vec<(String, Span)> = Vec::new();
        for name in entry
            .snapshot_exclude
            .map(Spanned::into_inner)
            .unwrap_or_default()
        {
            let span = name.span();
            let name = name.into_inner();
            if snapshot_exclude.iter().any(|(n, _)| *n == name) {
                problems.push((
                    span.start,
                    format!("{instance}: `{name}` is in `snapshot_exclude` twice"),
                ));
            } else {
                snapshot_exclude.push((name, span));
            }
        }
        let mut parameters = BTreeMap::new();
        let mut parameter_spans = BTreeMap::new();
        for (key, value) in entry.parameters {
            let spans = (key.span(), value.span());
            let key = key.into_inner();
            parameters.insert(key.clone(), value.into_inner());
            parameter_spans.insert(key, spans);
        }
        // What the instance is: a module (its reference), an included
        // project or a loaded slot (a placeholder until the include is
        // read: an empty `module`), or an empty slot (no instance).
        let (module, module_span, planned) = match (&entry.module, &entry.project, &entry.slot) {
            (Some(module), _, _) => (module.get_ref().clone(), module.span(), true),
            (None, Some(project), _) => (String::new(), project.span(), true),
            (None, None, Some(slot)) => match &entry.load {
                Some(load) if is_project_path(load.get_ref()) => (String::new(), load.span(), true),
                Some(load) => (load.get_ref().clone(), load.span(), true),
                None => (String::new(), slot.span(), false),
            },
            (None, None, None) => match &entry.device {
                // ADR 0038 §3: a device slot plans as its play side's sink.
                Some(device) => match device_slot(
                    &instance,
                    device,
                    entry.render.as_ref(),
                    root,
                    &mut problems,
                ) {
                    Some((slot, module)) => {
                        spans.devices.insert(instance.clone(), slot);
                        (module, device.span(), true)
                    }
                    None => (String::new(), device.span(), false),
                },
                None => (String::new(), entry_span.clone(), false),
            },
        };
        if entry.device.is_some() {
            for (key, given) in [("gpu", &gpu), ("pattern", &pattern)] {
                if let Some((_, span)) = given {
                    problems.push((
                        span.start,
                        format!(
                            "{instance}: `{key}` belongs on a primitive module instance, not on a device slot"
                        ),
                    ));
                }
            }
        }
        if entry.module.is_none() && entry.device.is_none() {
            for (key, given) in [("gpu", &gpu), ("pattern", &pattern)] {
                if let Some((_, span)) = given {
                    problems.push((
                        span.start,
                        format!(
                            "{instance}: `{key}` belongs on a primitive module instance, not on a project or a slot"
                        ),
                    ));
                }
            }
            let slot = entry.slot.as_ref().map(|slot| {
                let span = slot.span();
                let interface =
                    match slot::resolve(slot.get_ref(), span.start, templates) {
                        Ok(interface) => Some(interface),
                        Err(found) => {
                            problems.extend(found.into_iter().map(|(offset, message)| {
                                (offset, format!("{instance}: {message}"))
                            }));
                            None
                        }
                    };
                let map = entry
                    .map
                    .as_ref()
                    .map(|m| {
                        m.get_ref()
                            .iter()
                            .map(|(k, v)| {
                                (k.get_ref().clone(), k.span(), v.get_ref().clone(), v.span())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                locate::SlotSpans {
                    span,
                    interface,
                    load: entry.load.as_ref().map(|l| (l.get_ref().clone(), l.span())),
                    map,
                    voices: entry.voices.as_ref().and_then(|v| {
                        let spec = match *v.get_ref() {
                            model::VoicesKey::Table(spec) => spec,
                            model::VoicesKey::Count(n) => match model::voice_count(n) {
                                Ok(count) => model::VoicesSpec {
                                    count,
                                    legato: false,
                                    sleep: true,
                                },
                                Err(message) => {
                                    problems.push((v.span().start, format!("{instance}: {message}")));
                                    return None;
                                }
                            },
                            model::VoicesKey::Number(x) => {
                                problems.push((
                                    v.span().start,
                                    format!("{instance}: `voices` is a whole count from 1 to {}; {x} is not", slot::MAX_VOICES),
                                ));
                                return None;
                            }
                        };
                        Some((spec, v.span()))
                    }),
                }
            });
            let seed = entry.seed.as_ref().and_then(|s| match *s.get_ref() {
                model::SeedKey::Value(n) => Some((n, s.span())),
                model::SeedKey::Run => None,
            });
            let inherit_seed = entry
                .seed
                .as_ref()
                .filter(|s| *s.get_ref() == model::SeedKey::Run)
                .map(|s| s.span());
            if let Some(span) = &inherit_seed {
                let loads_module = slot.as_ref().is_some_and(|slot| {
                    slot.load
                        .as_ref()
                        .is_some_and(|(load, _)| !is_project_path(load))
                });
                if !loads_module {
                    problems.push((
                        span.start,
                        format!(
                            "{instance}: `seed = \"run\"` is a slot's that loads a module (ADR 0051 §5); an included project keeps its own seed scope"
                        ),
                    ));
                }
            }
            // ADR 0051 §10: a slot loading a module may have a seed too (a
            // project imported as its own inside keeps its streams); an
            // empty slot has nothing to seed.
            if let (Some(slot), Some((_, span))) = (&slot, &seed)
                && slot.load.is_none()
            {
                problems.push((
                    span.start,
                    format!("{instance}: `seed` is a seed scope; this slot holds nothing"),
                ));
            }
            let set = entry
                .set
                .as_ref()
                .map(|set| {
                    set.get_ref()
                        .iter()
                        .map(|(k, v)| (k.get_ref().clone(), k.span(), *v.get_ref()))
                        .collect()
                })
                .unwrap_or_default();
            spans.contents.insert(
                instance.clone(),
                locate::ContentSpans {
                    project: entry
                        .project
                        .as_ref()
                        .map(|p| (p.get_ref().clone(), p.span())),
                    slot,
                    seed,
                    inherit_seed,
                    set,
                    included: None,
                },
            );
        }
        spans.instances.insert(
            instance.clone(),
            InstanceSpans {
                key: key_span,
                module: module.clone(),
                module_span,
                parameters: parameter_spans,
                gpu,
                pattern,
                snapshot_exclude,
            },
        );
        if planned {
            def.instances.push(InstanceDef {
                name: instance,
                module,
                parameters,
                scope: None,
            });
        }
    }

    for connection in wiring.connections {
        let entry = connection.span();
        let connection = connection.into_inner();
        let from = (connection.from.get_ref().clone(), connection.from.span());
        let to = (connection.to.get_ref().clone(), connection.to.span());
        def.connections.push(ConnectionDef {
            from: from.0.clone(),
            to: to.0.clone(),
            scale: connection.scale.as_ref().map(|s| *s.get_ref()),
        });
        spans.connections.push(ConnectionSpans {
            entry,
            from,
            to,
            scale: connection.scale.as_ref().map(|s| (*s.get_ref(), s.span())),
            slot_ends: Vec::new(),
        });
    }

    let mut exported = Exports::default();
    for (name, targets, group, range, values) in fan_out(exports.inputs) {
        if range.is_some() || values.is_some() {
            problems.push((
                name.1.start,
                format!(
                    "export `{}`: `min` and `max` or `values` give an exported parameter its range or value set (ADR 0042, 0043); an exported input has none",
                    name.0
                ),
            ));
        }
        exported.inputs.push(InputExport {
            name: name.0.clone(),
            to: targets.iter().map(|(t, _)| t.clone()).collect(),
        });
        spans
            .exports
            .push(export_spans(ExportKind::Input, name, targets, group));
    }
    for (name, target) in exports.outputs {
        let (key, span) = ((name.get_ref().clone(), name.span()), target.span());
        let target = target.into_inner();
        let targets = vec![(target.from.clone(), span)];
        exported.outputs.push(OutputExport {
            name: key.0.clone(),
            from: target.from,
        });
        spans
            .exports
            .push(export_spans(ExportKind::Output, key, targets, target.group));
    }
    for (name, targets, group, range, values) in fan_out(exports.parameters) {
        // ADR 0043: a value set's range is its span.
        let range = range.or_else(|| {
            let values = values.as_ref()?;
            Some((values.first()?.0, values.last()?.0))
        });
        exported.parameters.push(ParameterExport {
            name: name.0.clone(),
            to: targets.iter().map(|(t, _)| t.clone()).collect(),
            range: range.map(|(min, max)| signal_core::Range { min, max }),
            values: values.map(|set| {
                set.into_iter()
                    .map(|(value, label)| signal_graph::ExportValue { value, label })
                    .collect()
            }),
        });
        spans
            .exports
            .push(export_spans(ExportKind::Parameter, name, targets, group));
    }
    def.exports = exported;
    (def, spans, problems)
}

/// An export name and its targets, each with its span, its schematic group,
/// its own range (ADR 0042) and its own value set (ADR 0043).
pub(super) type FanOut = (
    (String, Span),
    Vec<(String, Span)>,
    Option<String>,
    Option<(f64, f64)>,
    Option<Vec<(f64, String)>>,
);

/// Export tables as names and target lists; a single target string is a list
/// of one at the string's span (the table form's: the table's span).
fn fan_out(table: ExportTargets) -> Vec<FanOut> {
    fn list(targets: Targets, span: Span) -> Vec<(String, Span)> {
        match targets {
            Targets::One(target) => vec![(target, span)],
            Targets::Many(list) => list
                .into_iter()
                .map(|t| (t.get_ref().clone(), t.span()))
                .collect(),
            Targets::Table { to, .. } => list(*to, span),
        }
    }
    table
        .into_iter()
        .map(|(name, targets)| {
            let span = targets.span();
            let targets = targets.into_inner();
            let group = targets.group().map(str::to_owned);
            let range = targets.range();
            let values = targets.values().map(<[(f64, String)]>::to_vec);
            (
                (name.get_ref().clone(), name.span()),
                list(targets, span),
                group,
                range,
                values,
            )
        })
        .collect()
}

fn export_spans(
    kind: ExportKind,
    name: (String, Span),
    targets: Vec<(String, Span)>,
    group: Option<String>,
) -> ExportSpans {
    ExportSpans {
        kind,
        name: name.0,
        key: name.1,
        targets,
        group,
    }
}
