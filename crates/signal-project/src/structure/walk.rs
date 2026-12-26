//! The levels of a project walked ([`Walk`]).

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use signal_core::{Direction, Snap};
use signal_graph::{CompositeDef, InstanceDef};

use super::inside::{first_target, parameter_json, port_json, with_targets};
use super::{Endpoint, Walk, Written};
use crate::slot::Role;

impl Walk<'_> {
    pub(super) fn reach(
        &self,
        def: &CompositeDef,
        prefix: &str,
        first: &mut BTreeMap<String, String>,
    ) {
        for instance in self.project.in_source_order(def) {
            if let Some(inner) = self.by_name.get(instance.module.as_str()) {
                let address = format!("{prefix}/{}", instance.name);
                if !first.contains_key(&inner.name) {
                    first.insert(inner.name.clone(), address.clone());
                    self.reach(inner, &address, first);
                }
            }
        }
    }

    /// A level: its instances and connections. `prefix` is the address of an
    /// instance of it (empty for the top level); `relative` names its parts
    /// without the leading `/`.
    pub(super) fn level(&self, def: &CompositeDef, prefix: &str, relative: bool) -> Value {
        let lead = if relative { "" } else { "/" };
        let instances: Vec<Value> = self
            .project
            .written_order(def)
            .into_iter()
            .map(|written| {
                let instance = match written {
                    Written::Instance(instance) => instance,
                    Written::EmptySlot(name) => return self.slot_box(def, name, None, lead),
                };
                if self.project.def_spans(def).is_some_and(|s| {
                    s.contents
                        .get(&instance.name)
                        .is_some_and(|c| c.slot.is_some())
                }) {
                    return self.slot_box(def, &instance.name, Some(instance), lead);
                }
                let name = &instance.name;
                let at = |port: &str| format!("{lead}{name}.{port}");
                let (composite, ports, parameters) =
                    match self.by_name.get(instance.module.as_str()) {
                        Some(inner) => {
                            let (ports, parameters) = self.interface(inner, &at);
                            (true, ports, parameters)
                        }
                        None => match self.registry.get(&instance.module) {
                            Some(module) => (
                                false,
                                module
                                    .descriptor
                                    .ports
                                    .iter()
                                    .map(|p| {
                                        port_json(
                                            p.name,
                                            &at(p.name),
                                            p.direction,
                                            Some(Endpoint::Port(p)),
                                        )
                                    })
                                    .collect(),
                                module
                                    .descriptor
                                    .parameters
                                    .iter()
                                    .map(|p| parameter_json(p, p.name, &at(p.name)))
                                    .collect(),
                            ),
                            None => (false, Vec::new(), Vec::new()),
                        },
                    };
                let mut box_json = json!({
                    "name": name,
                    "address": format!("{lead}{name}"),
                    "module": instance.module,
                    "composite": composite,
                    "ports": ports,
                    "parameters": parameters,
                });
                // ADR 0038 §3 (additive): a top-level play side's role and
                // layout; `std.audio_out` is `main`, stereo.
                if def.name.is_empty() {
                    let device = match self.project.device_slots().get(name) {
                        Some(slot) => Some(json!({"role": slot.role, "play": slot.play, "ports": slot.ports, "capture": slot.capture, "written": true})),
                        None if instance.module == crate::device::STEREO_SINK => Some(
                            json!({"role": signal_output::MAIN, "play": "stereo", "written": false}),
                        ),
                        None => None,
                    };
                    if let (Some(device), Value::Object(fields)) = (device, &mut box_json) {
                        fields.insert("device".to_owned(), device);
                    }
                }
                box_json
            })
            .collect();
        let connections: Vec<Value> = def
            .connections
            .iter()
            .map(|c| {
                let mut converters: Vec<Value> = Vec::new();
                for from in self.primitives(def, prefix, &c.from, true) {
                    for to in self.primitives(def, prefix, &c.to, false) {
                        if let Some(entry) = self.converters.get(&(from.clone(), to))
                            && !converters.contains(entry)
                        {
                            converters.push(entry.clone());
                        }
                    }
                }
                json!({
                    "from": format!("{lead}{}", c.from),
                    "to": format!("{lead}{}", c.to),
                    "scale": c.scale,
                    "converters": converters,
                })
            })
            .collect();
        json!({"instances": instances, "connections": connections})
    }

    /// ADR 0037 §7: a slot's box as `graph` gives it. Its ports and
    /// parameters are its interface's, loaded or not (a matched parameter
    /// with the range and default of the content's), its `module` the
    /// content as written (`""` when empty), and `slot` what the plan build
    /// decided: `{interface, from, load, project, matches, unmatched,
    /// unheard, dropped}`.
    fn slot_box(
        &self,
        def: &CompositeDef,
        name: &str,
        instance: Option<&InstanceDef>,
        lead: &str,
    ) -> Value {
        let spans = self.project.def_spans(def);
        let written = spans
            .and_then(|s| s.contents.get(name))
            .and_then(|c| c.slot.as_ref());
        let key = if def.name.is_empty() {
            format!("/{name}")
        } else {
            format!("{}/{name}", def.name)
        };
        let resolution = self.slots.get(&key);
        let interface = resolution
            .map(|r| r.interface.clone())
            .or_else(|| written.and_then(|w| w.interface.clone()))
            .unwrap_or_default();
        let load = written.and_then(|w| w.load.as_ref().map(|(l, _)| l.clone()));
        let module = instance.map_or(String::new(), |i| i.module.clone());
        let at = |port: &str| format!("{lead}{name}.{port}");
        let matched = |port: &str| -> Option<&str> {
            resolution?
                .matches
                .iter()
                .find(|m| m.port == port)
                .and_then(|m| m.content.as_deref())
        };
        // The content's own parameters, to give a matched one its range.
        let content_parameters: Vec<Value> = match self.by_name.get(module.as_str()) {
            Some(inner) => self.interface(inner, &|_| String::new()).1,
            None => self
                .registry
                .get(&module)
                .map(|m| {
                    m.descriptor
                        .parameters
                        .iter()
                        .map(|p| parameter_json(p, p.name, ""))
                        .collect()
                })
                .unwrap_or_default(),
        };
        let mut ports = Vec::new();
        let mut parameters = Vec::new();
        for port in &interface.ports {
            let mut value = json!({
                "name": port.name,
                "address": at(&port.name),
                "shape": serde_json::to_value(port).ok().and_then(|v| v.get("shape").cloned()),
                "rate": port.rate,
                "kind": port.kind,
                "unit": port.unit,
                "range": port.range.map(|(min, max)| json!({"min": min, "max": max})),
            });
            if let (Some(group), Value::Object(fields)) = (&port.group, &mut value) {
                fields.insert("group".to_owned(), json!(group));
            }
            // ADR 0045 §9: an auto port's inferred fields and their end.
            if let (Some(auto), Value::Object(fields)) = (&port.auto, &mut value) {
                fields.insert("auto".to_owned(), json!(auto));
            }
            match port.role {
                Role::Input | Role::Output => {
                    if let Value::Object(fields) = &mut value {
                        let direction = if port.role == Role::Output {
                            "out"
                        } else {
                            "in"
                        };
                        fields.insert("direction".to_owned(), json!(direction));
                    }
                    ports.push(value);
                }
                Role::Parameter => {
                    let found = matched(&port.name).and_then(|content| {
                        content_parameters
                            .iter()
                            .find(|p| p["name"].as_str() == Some(content))
                            .cloned()
                    });
                    let value = match found {
                        Some(mut p) => {
                            if let Value::Object(fields) = &mut p {
                                fields.insert("name".to_owned(), json!(port.name));
                                fields.insert("address".to_owned(), json!(at(&port.name)));
                                if port.unit.is_some() {
                                    fields.insert("unit".to_owned(), json!(port.unit));
                                }
                                if let Some(group) = &port.group {
                                    fields.insert("group".to_owned(), json!(group));
                                }
                            }
                            p
                        }
                        None => {
                            if let Value::Object(fields) = &mut value {
                                fields.remove("shape");
                                fields.insert("default".to_owned(), Value::Null);
                                fields.insert("combine".to_owned(), Value::Null);
                            }
                            value
                        }
                    };
                    parameters.push(value);
                }
            }
        }
        let unmatched: Vec<Value> = resolution
            .map(|r| {
                r.matches
                    .iter()
                    .filter(|m| m.content.is_none())
                    .map(|m| json!({"port": m.port, "reason": m.reason}))
                    .collect()
            })
            .unwrap_or_default();
        json!({
            "name": name,
            "address": format!("{lead}{name}"),
            "module": load.clone().unwrap_or_default(),
            "composite": instance.is_some() && self.by_name.contains_key(module.as_str()),
            "ports": ports,
            "parameters": parameters,
            "slot": {
                "interface": interface,
                "from": interface.from,
                "load": load,
                "project": load.as_deref().is_some_and(crate::is_project_path),
                "map": written.map(|w| {
                    w.map
                        .iter()
                        .map(|(k, _, v, _)| {
                            let value = match v {
                                crate::model::MapValue::Name(name) => json!(name),
                                crate::model::MapValue::Unmatched => json!(false),
                            };
                            (k.clone(), value)
                        })
                        .collect::<Map<String, Value>>()
                }),
                "matches": resolution.map(|r| r.matches.clone()).unwrap_or_default(),
                "unmatched": unmatched,
                "unheard": resolution.map(|r| r.unheard.clone()).unwrap_or_default(),
                "dropped": resolution.map(|r| r.dropped.clone()).unwrap_or_default(),
                "inside": self.inside_of(&def.name, name, load.as_deref()).json(),
                // ADR 0044 §7 (additive): a polyphonic slot's voices; null
                // for a slot without `voices`.
                "voices": resolution.and_then(|r| r.voices.as_ref()),
            },
        })
    }

    /// A composite's ports and parameters as an instance of it shows them:
    /// its exports, with the shape of what they reach, at `at(name)`.
    pub(super) fn interface(
        &self,
        inner: &CompositeDef,
        at: &dyn Fn(&str) -> String,
    ) -> (Vec<Value>, Vec<Value>) {
        let mut ports = Vec::new();
        for export in &inner.exports.inputs {
            let found = export.to.first().and_then(|t| self.endpoint(inner, t));
            ports.push(port_json(
                &export.name,
                &at(&export.name),
                Direction::In,
                found,
            ));
        }
        for export in &inner.exports.outputs {
            let found = self.endpoint(inner, &export.from);
            ports.push(port_json(
                &export.name,
                &at(&export.name),
                Direction::Out,
                found,
            ));
        }
        let parameters = inner
            .exports
            .parameters
            .iter()
            .filter_map(|export| {
                let target = export.to.first()?;
                match self.endpoint(inner, target)? {
                    Endpoint::Parameter(p) => {
                        // ADR 0042: the export's own range, else an inner
                        // export's on the way.
                        let mut p = *p;
                        if let Some(range) = self.export_range(inner, &export.name) {
                            p.range = range;
                        }
                        let mut value = parameter_json(&p, &export.name, &at(&export.name));
                        // ADR 0043: its own value set, else the one its
                        // targets share, kept to its own range, read as they
                        // read it; none when they share none (as the plan).
                        if let Value::Object(fields) = &mut value {
                            fields.remove("values");
                            fields.remove("snap");
                            if let Some((values, snap)) = self.export_values(inner, &export.name) {
                                fields.insert("values".to_owned(), values);
                                if snap == Snap::Positive {
                                    fields.insert("snap".to_owned(), json!(snap));
                                }
                            }
                        }
                        Some(value)
                    }
                    Endpoint::Port(_) => None,
                }
            })
            .collect();
        (ports, parameters)
    }

    pub(super) fn exported_inputs(&self, def: &CompositeDef) -> Value {
        Value::Array(
            def.exports
                .inputs
                .iter()
                .map(|e| {
                    let found = e.to.first().and_then(|t| self.endpoint(def, t));
                    with_targets(
                        port_json(&e.name, &e.name, Direction::In, found),
                        "to",
                        json!(e.to),
                    )
                })
                .collect(),
        )
    }

    pub(super) fn exported_outputs(&self, def: &CompositeDef) -> Value {
        Value::Array(
            def.exports
                .outputs
                .iter()
                .map(|e| {
                    let found = self.endpoint(def, &e.from);
                    with_targets(
                        port_json(&e.name, &e.name, Direction::Out, found),
                        "from",
                        json!(e.from),
                    )
                })
                .collect(),
        )
    }

    pub(super) fn exported_parameters(&self, def: &CompositeDef) -> Value {
        Value::Array(
            def.exports
                .parameters
                .iter()
                .map(|e| {
                    let mut value = json!({"name": e.name, "to": e.to});
                    if let Value::Object(fields) = &mut value {
                        if let Some(range) = e.range {
                            fields.insert("range".to_owned(), json!(range));
                        }
                        if let Some(values) = &e.values {
                            fields.insert("values".to_owned(), json!(values));
                        }
                    }
                    value
                })
                .collect(),
        )
    }

    /// The primitive port or parameter that endpoint `text` of `def` reaches
    /// (an export's first target, recursively).
    fn endpoint(&self, def: &CompositeDef, text: &str) -> Option<Endpoint> {
        let (instance, port) = text.split_once('.')?;
        let instance = self.instance(def, instance)?;
        if let Some(inner) = self.by_name.get(instance.module.as_str()) {
            let key = (inner.name.as_str(), port);
            let target = self
                .outputs
                .get(&key)
                .and_then(|all| all.first().copied())
                .or_else(|| first_target(&self.inputs, key))
                .or_else(|| first_target(&self.parameters, key))?;
            return self.endpoint(inner, target);
        }
        let descriptor = &self.registry.get(&instance.module)?.descriptor;
        descriptor
            .ports
            .iter()
            .find(|p| p.name == port)
            .map(Endpoint::Port)
            .or_else(|| {
                descriptor
                    .parameters
                    .iter()
                    .find(|p| p.name == port)
                    .map(Endpoint::Parameter)
            })
    }

    /// The flattened primitive ports endpoint `text` of `def` reaches, `def`
    /// instantiated at `prefix`: one for a source (`out`), every target of a
    /// fanned-out export for a target.
    pub(super) fn primitives(
        &self,
        def: &CompositeDef,
        prefix: &str,
        text: &str,
        out: bool,
    ) -> Vec<String> {
        let Some((name, port)) = text.split_once('.') else {
            return Vec::new();
        };
        let Some(instance) = self.instance(def, name) else {
            return Vec::new();
        };
        let address = format!("{prefix}/{name}");
        let Some(inner) = self.by_name.get(instance.module.as_str()) else {
            return vec![format!("{address}.{port}")];
        };
        let key = (inner.name.as_str(), port);
        if out {
            self.outputs
                .get(&key)
                .into_iter()
                .flatten()
                .flat_map(|from| self.primitives(inner, &address, from, true))
                .collect()
        } else {
            self.inputs
                .get(&key)
                .into_iter()
                .chain(self.parameters.get(&key))
                .flatten()
                .flat_map(|targets| targets.iter())
                .flat_map(|t| self.primitives(inner, &address, t, false))
                .collect()
        }
    }

    /// ADR 0042: the range exported parameter `name` of `def` declares, else
    /// the intersection of every target's (a primitive parameter's, or an
    /// inner export's, recursively), as the plan and the panel take it.
    fn export_range(&self, def: &CompositeDef, name: &str) -> Option<signal_core::Range> {
        let export = def.exports.parameters.iter().find(|e| e.name == name)?;
        if export.range.is_some() {
            return export.range;
        }
        let mut shared: Option<signal_core::Range> = None;
        for target in &export.to {
            let Some(range) = self.target_range(def, target) else {
                continue;
            };
            shared = Some(match shared {
                Some(a) => signal_core::Range {
                    min: a.min.max(range.min),
                    max: a.max.min(range.max),
                },
                None => range,
            });
        }
        shared
    }

    /// The range of target `text` (`inst.param`) of `def`.
    fn target_range(&self, def: &CompositeDef, text: &str) -> Option<signal_core::Range> {
        let (instance, port) = text.split_once('.')?;
        let instance = self.instance(def, instance)?;
        if let Some(inner) = self.by_name.get(instance.module.as_str()) {
            return self.export_range(inner, port);
        }
        let descriptor = &self.registry.get(&instance.module)?.descriptor;
        descriptor
            .parameters
            .iter()
            .find(|p| p.name == port)
            .map(|p| p.range)
    }

    /// ADR 0043: the value set of exported parameter `name` of `def`, as
    /// the plan takes it: the one it declares, else the one all its targets
    /// share (a primitive's, or an inner export's), kept to its own range;
    /// with the rule it is read by ([`Snap::Positive`] when every target
    /// reads it so). As `[{value, label}]`.
    fn export_values(&self, def: &CompositeDef, name: &str) -> Option<(Value, Snap)> {
        let (set, snap) = self.export_set(def, name)?;
        let values: Vec<Value> = set
            .iter()
            .map(|(value, label)| json!({"value": value, "label": label}))
            .collect();
        Some((Value::Array(values), snap))
    }

    fn export_set(&self, def: &CompositeDef, name: &str) -> Option<(Vec<(f64, String)>, Snap)> {
        let export = def.exports.parameters.iter().find(|e| e.name == name)?;
        let mut sets = Vec::new();
        let mut positive = true;
        for target in &export.to {
            let (set, snap) = self.target_set(def, target);
            positive &= snap == Snap::Positive;
            sets.push(set);
        }
        let snap = if positive && !sets.is_empty() {
            Snap::Positive
        } else {
            Snap::Nearest
        };
        if let Some(values) = &export.values {
            let set = values.iter().map(|v| (v.value, v.label.clone())).collect();
            return Some((set, snap));
        }
        let first = sets.first()?.clone()?;
        if !sets.iter().all(|s| s.as_ref() == Some(&first)) {
            return None;
        }
        let kept: Vec<(f64, String)> = match export.range {
            Some(range) => first
                .into_iter()
                .filter(|(v, _)| range.min <= *v && *v <= range.max)
                .collect(),
            None => first,
        };
        (!kept.is_empty()).then_some((kept, snap))
    }

    /// The value set of target `text` (`inst.param`) of `def`, and its rule.
    fn target_set(&self, def: &CompositeDef, text: &str) -> (Option<Vec<(f64, String)>>, Snap) {
        let Some((instance, port)) = text.split_once('.') else {
            return (None, Snap::Nearest);
        };
        let Some(instance) = self.instance(def, instance) else {
            return (None, Snap::Nearest);
        };
        if let Some(inner) = self.by_name.get(instance.module.as_str()) {
            return match self.export_set(inner, port) {
                Some((set, snap)) => (Some(set), snap),
                None => (None, Snap::Nearest),
            };
        }
        let parameter = self
            .registry
            .get(&instance.module)
            .and_then(|m| m.descriptor.parameters.iter().find(|p| p.name == port));
        match parameter {
            Some(p) => (
                p.values.map(|values| {
                    values
                        .iter()
                        .map(|v| (v.value, v.label.to_owned()))
                        .collect()
                }),
                p.snap,
            ),
            None => (None, Snap::Nearest),
        }
    }

    /// Instance `name` of `def`.
    pub(super) fn instance(&self, def: &CompositeDef, name: &str) -> Option<&'_ InstanceDef> {
        self.instances.get(def.name.as_str())?.get(name).copied()
    }
}
