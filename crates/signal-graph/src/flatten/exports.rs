//! What a composite exports: its ports and parameters, with their ranges.

use std::collections::{BTreeMap, BTreeSet};

use signal_core::{InstanceAddress, PortAddress, Range, Snap};

use super::{Flattener, Interface, Local, Locals, valid_name};
use crate::def::CompositeDef;
use crate::error::GraphError;

impl<'a> Flattener<'a> {
    /// Reports invalid, colliding and empty exports of `def`.
    pub(super) fn check_exports(&mut self, def: &CompositeDef, scope: Option<&InstanceAddress>) {
        let exports = &def.exports;
        let names = exports
            .inputs
            .iter()
            .map(|e| &e.name)
            .chain(exports.outputs.iter().map(|e| &e.name))
            .chain(exports.parameters.iter().map(|e| &e.name));
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for name in names {
            *counts.entry(name.as_str()).or_default() += 1;
        }
        for (name, count) in counts {
            if !valid_name(name) {
                self.errors.push(GraphError::InvalidName {
                    scope: scope.cloned(),
                    name: name.to_owned(),
                });
            } else if count > 1 {
                self.errors.push(GraphError::ExportNameCollision {
                    scope: scope.cloned(),
                    composite: def.name.clone(),
                    name: name.to_owned(),
                });
            }
        }

        let fan_outs = exports
            .inputs
            .iter()
            .map(|e| (&e.name, &e.to))
            .chain(exports.parameters.iter().map(|e| (&e.name, &e.to)));
        let mut empty: Vec<&String> = fan_outs
            .filter(|(_, to)| to.is_empty())
            .map(|(name, _)| name)
            .collect();
        empty.sort();
        for name in empty {
            self.errors.push(GraphError::EmptyExport {
                scope: scope.cloned(),
                composite: def.name.clone(),
                name: name.clone(),
            });
        }

        // ADR 0054 §1: a parameter takes its control or one connection, never both: neither an
        // inner connection nor an exported input (a connection from outside) onto it.
        for export in &exports.parameters {
            for parameter in &export.to {
                if def.connections.iter().any(|c| c.to == *parameter)
                    || exports.inputs.iter().any(|i| i.to.contains(parameter))
                {
                    self.errors.push(GraphError::ControlAndConnection {
                        scope: scope.cloned(),
                        composite: def.name.clone(),
                        name: export.name.clone(),
                        parameter: parameter.clone(),
                    });
                }
            }
        }
    }

    /// The exports of `def` as primitive ports, reporting unresolvable targets.
    pub(super) fn interface(
        &mut self,
        def: &CompositeDef,
        scope: Option<&InstanceAddress>,
        locals: &Locals<'_>,
    ) -> Interface {
        let mut interface = Interface::default();
        let exports = &def.exports;

        let mut inputs: Vec<_> = exports.inputs.iter().map(|e| (&e.name, &e.to)).collect();
        inputs.sort();
        for (name, targets) in inputs {
            let ports = self.export_targets(scope, locals, targets, false);
            interface.inputs.insert(name.clone(), ports);
        }

        let mut parameters: Vec<_> = exports
            .parameters
            .iter()
            .map(|e| (&e.name, &e.to, e.range, e.values.as_deref()))
            .collect();
        parameters.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
        for (name, targets, declared, values) in parameters {
            let mut set = self.export_values(def, scope, locals, name, targets, values);
            let ports = self.export_targets(scope, locals, targets, true);
            interface.parameters.insert(name.clone(), ports);
            let range = self.export_range(def, scope, locals, name, targets, declared);
            // ADR 0043: an own range with a value set taken from the targets
            // keeps the values inside it; none left is refused.
            if let (Some(declared), None, Some((entries, _))) = (declared, values, &mut set) {
                let allowed = crate::allowed_text(entries.iter().map(|(v, l)| (*v, l.as_str())));
                entries.retain(|(v, _)| declared.min <= *v && *v <= declared.max);
                if entries.is_empty() {
                    self.errors.push(GraphError::ExportRangeWithoutValues {
                        scope: scope.cloned(),
                        composite: def.name.clone(),
                        name: name.clone(),
                        range: declared,
                        allowed,
                    });
                }
            }
            if let Some((entries, snap)) = set.filter(|(entries, _)| !entries.is_empty()) {
                interface.value_sets.insert(name.clone(), entries);
                interface.snaps.insert(name.clone(), snap);
            }
            interface.ranges.insert(name.clone(), range);
        }

        let mut outputs: Vec<_> = exports.outputs.iter().map(|e| (&e.name, &e.from)).collect();
        outputs.sort();
        for (name, from) in outputs {
            if let Some((local, port)) = self.endpoint(scope, locals, from)
                && let Some(port) = self.ok(local.source(port))
            {
                interface.outputs.insert(name.clone(), port);
            }
        }
        interface
    }

    /// ADR 0042: the range of exported parameter `name`: `declared`, which
    /// must lie inside every target's range (a primitive parameter's, or an
    /// inner composite's export's), else the intersection of the targets'
    /// ranges (the narrowest, as the panel's control and `describe` have
    /// it).
    fn export_range(
        &mut self,
        def: &CompositeDef,
        scope: Option<&InstanceAddress>,
        locals: &Locals<'_>,
        name: &str,
        targets: &[String],
        declared: Option<Range>,
    ) -> Option<Range> {
        let narrow = |a: Option<Range>, b: Range| match a {
            Some(a) => Range {
                min: a.min.max(b.min),
                max: a.max.min(b.max),
            },
            None => b,
        };
        let mut sorted: Vec<&String> = targets.iter().collect();
        sorted.sort();
        let mut shared: Option<Range> = None;
        for target in sorted {
            let Some((instance, port)) = target.split_once('.') else {
                continue;
            };
            let Some((_, Some(local))) = locals.get(instance) else {
                continue;
            };
            let range = match local {
                Local::Primitive(descriptor) => descriptor
                    .parameters
                    .iter()
                    .find(|p| p.name == port)
                    .map(|p| p.range),
                Local::Composite(inner) => inner.ranges.get(port).copied().flatten(),
            };
            let Some(range) = range else {
                continue;
            };
            if let Some(declared) = declared
                && !(range.min <= declared.min && declared.max <= range.max)
            {
                self.errors.push(GraphError::ExportRangeOutside {
                    scope: scope.cloned(),
                    composite: def.name.clone(),
                    name: name.to_owned(),
                    target: target.clone(),
                    ranges: Box::new([declared, range]),
                });
            }
            shared = Some(narrow(shared, range));
        }
        declared.or(shared)
    }

    /// ADR 0043: the value set of exported parameter `name`: `declared`,
    /// each value of which must be allowed by every target that has a value
    /// set (a primitive's, or an inner export's), else the set every target
    /// shares (`None` when one has none or two differ); with the rule it is
    /// read by ([`Snap::Positive`] when every target reads it so).
    fn export_values(
        &mut self,
        def: &CompositeDef,
        scope: Option<&InstanceAddress>,
        locals: &Locals<'_>,
        name: &str,
        targets: &[String],
        declared: Option<&[crate::def::ExportValue]>,
    ) -> Option<(Vec<(f64, String)>, Snap)> {
        let mut sorted: Vec<&String> = targets.iter().collect();
        sorted.sort();
        let mut sets: Vec<Option<Vec<(f64, String)>>> = Vec::new();
        let mut positive = true;
        for target in sorted {
            let Some((instance, port)) = target.split_once('.') else {
                continue;
            };
            let Some((_, Some(local))) = locals.get(instance) else {
                continue;
            };
            let (set, snap): (Option<Vec<(f64, String)>>, Snap) = match local {
                Local::Primitive(descriptor) => {
                    let p = descriptor.parameters.iter().find(|p| p.name == port);
                    (
                        p.and_then(|p| p.values).map(|values| {
                            values
                                .iter()
                                .map(|v| (v.value, v.label.to_owned()))
                                .collect()
                        }),
                        p.map(|p| p.snap).unwrap_or_default(),
                    )
                }
                Local::Composite(inner) => (
                    inner.value_sets.get(port).cloned(),
                    inner.snaps.get(port).copied().unwrap_or_default(),
                ),
            };
            positive &= snap == Snap::Positive;
            if let (Some(declared), Some(set)) = (declared, &set) {
                for entry in declared {
                    if !set.iter().any(|(v, _)| *v == entry.value) {
                        self.errors.push(GraphError::ExportValueOutside {
                            scope: scope.cloned(),
                            composite: def.name.clone(),
                            name: name.to_owned(),
                            value: entry.value,
                            target: Box::new((
                                target.clone(),
                                crate::allowed_text(set.iter().map(|(v, l)| (*v, l.as_str()))),
                            )),
                        });
                    }
                }
            }
            sets.push(set);
        }
        let snap = if positive && !sets.is_empty() {
            Snap::Positive
        } else {
            Snap::Nearest
        };
        if let Some(declared) = declared {
            return Some((
                declared
                    .iter()
                    .map(|e| (e.value, e.label.clone()))
                    .collect(),
                snap,
            ));
        }
        let first = sets.first()?.clone()?;
        sets.iter()
            .all(|s| s.as_ref() == Some(&first))
            .then_some((first, snap))
    }

    fn export_targets(
        &mut self,
        scope: Option<&InstanceAddress>,
        locals: &Locals<'_>,
        targets: &[String],
        parameters_only: bool,
    ) -> Vec<PortAddress> {
        let mut sorted: Vec<&String> = targets.iter().collect();
        sorted.sort();
        let mut ports = BTreeSet::new();
        for target in sorted {
            if let Some((local, port)) = self.endpoint(scope, locals, target)
                && let Some(resolved) = self.ok(local.targets(port, parameters_only))
            {
                ports.extend(resolved);
            }
        }
        ports.into_iter().collect()
    }

    /// The value of `result`, recording its error instead.
    pub(super) fn ok<T>(&mut self, result: Result<T, GraphError>) -> Option<T> {
        result.map_err(|error| self.errors.push(error)).ok()
    }
}
