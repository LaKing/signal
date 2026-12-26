//! The project's structure as written (ADR 0026 §1), for the UI protocol's
//! `graph` message (`docs/ui-protocol.md`): the top level's instances and
//! connections and, for every composite the project uses, the same for its
//! inside with its exports. Nothing is flattened; the converters the
//! compiler inserted are listed on the connections they join, read from the
//! plan's warnings. Control-thread code: it allocates.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use signal_core::{ParameterDescriptor, PortDescriptor, Registry};
use signal_graph::{CompositeDef, ExecutionPlan, GraphWarning, InstanceDef};

use crate::Project;
use crate::locate::{DefSpans, ExportKind};
use crate::slot::SlotResolution;

mod inside;
mod library;
mod walk;

use inside::{parameter_json, port_json};
use library::library_entries;
pub use library::{library_modules, library_parameters, modules_without_inside};

/// What a written endpoint (`instance.port`) finally reaches.
enum Endpoint {
    Port(&'static PortDescriptor),
    Parameter(&'static ParameterDescriptor),
}

/// A composite's exports of one name, by (composite, export name): an
/// output's source, or the targets of an input or a parameter, in source order.
type ByExport<'a, T> = BTreeMap<(&'a str, &'a str), Vec<T>>;

struct Walk<'a> {
    project: &'a Project,
    registry: &'a Registry,
    by_name: BTreeMap<&'a str, &'a CompositeDef>,
    /// Each definition's instances by name (the top level's under its own name).
    instances: BTreeMap<&'a str, BTreeMap<&'a str, &'a InstanceDef>>,
    outputs: ByExport<'a, &'a str>,
    inputs: ByExport<'a, &'a [String]>,
    parameters: ByExport<'a, &'a [String]>,
    /// (flattened source port, flattened target) → the converter between.
    converters: BTreeMap<(String, String), Value>,
    /// ADR 0037: what the plan build decided for each slot, by its address
    /// as [`SlotResolution::slot`] writes it (`/fx`, `<composite>/fx`).
    slots: BTreeMap<String, SlotResolution>,
    /// ADR 0044 §5: the polyphonic slots' generated composites, by name.
    generated: BTreeMap<String, CompositeDef>,
}

/// An entry of a level in the order its file writes them: an instance of
/// the plan, or an empty slot (which plans as nothing, ADR 0037 §5).
enum Written<'a> {
    Instance(&'a InstanceDef),
    EmptySlot(&'a str),
}

impl Project {
    /// The structure as written, of this project and its plan `plan`
    /// (`docs/ui-protocol.md` "graph"): `{"top": level, "composites":
    /// {name: level with "inputs", "outputs", "parameters"}}`. Instances and
    /// connections are in source order, composites in name order. Inside a
    /// composite, addresses are relative to an instance of it (`kick.out`);
    /// its connections' converters are those of its first instance in source
    /// order (a type's rates are the same in every instance).
    pub fn structure(&self, plan: &ExecutionPlan, registry: &Registry) -> Value {
        let type_of: BTreeMap<&str, &str> = plan
            .instances
            .iter()
            .map(|i| (i.address.as_str(), i.type_name))
            .collect();
        let mut converters = BTreeMap::new();
        for warning in &plan.warnings {
            if let GraphWarning::ConverterInserted {
                from,
                to,
                converter,
                conversion,
                from_rate,
                to_rate,
                ..
            } = warning
            {
                let name = converter.segments().last().unwrap_or_default();
                converters.insert(
                    (from.as_str().to_owned(), to.as_str().to_owned()),
                    json!({
                        "name": name,
                        "module": type_of.get(converter.as_str()),
                        "conversion": conversion.to_string(),
                        "fromRate": from_rate.get(),
                        "toRate": to_rate.get(),
                    }),
                );
            }
        }
        let mut walk = self.walk(registry, converters);
        // ADR 0037 §7: the slots' match tables, built only when there are slots.
        if self.has_slots()
            && let Ok(planned) = self.plan(registry)
        {
            walk.generated = planned
                .generated
                .into_iter()
                .map(|d| (d.name.clone(), d))
                .collect();
            walk.slots = planned
                .slots
                .into_iter()
                .map(|r| (r.slot.clone(), r))
                .collect();
        }
        // The first instance (in source order) of every composite reached.
        let mut first = BTreeMap::new();
        walk.reach(&self.root, "", &mut first);
        let top = walk.level(&self.root, "", false);
        let mut composites = Map::new();
        for (name, prefix) in &first {
            // A library composite's instance shows its interface; its inside
            // is not opened in the UI yet (ADR 0027 §6, a later issue).
            if name.starts_with(signal_core::LIBRARY_PREFIX) {
                continue;
            }
            let Some(def) = walk.by_name.get(name.as_str()) else {
                continue;
            };
            composites.insert(name.clone(), self.composite_level(&walk, def, prefix));
        }
        // ADR 0037, editable insides: a slot's own inside shows the slot's
        // interface on its frame, and the inside a slot would get when it
        // is first edited is given for the read-only view (`insides`,
        // additive: absent without slots).
        let insides = walk.insides(&mut composites);
        let mut graph = json!({"top": top, "composites": composites});
        if !insides.is_empty()
            && let Value::Object(fields) = &mut graph
        {
            fields.insert("insides".to_owned(), Value::Object(insides));
        }
        graph
    }

    /// Composite `def`'s level as `graph` gives it in `composites`: its
    /// inside (instances and connections, addresses relative to an instance
    /// of it at `prefix`) with its exported `inputs`, `outputs` and
    /// `parameters`, each carrying its `order` and `group`.
    fn composite_level(&self, walk: &Walk<'_>, def: &CompositeDef, prefix: &str) -> Value {
        let name = def.name.as_str();
        let mut level = walk.level(def, prefix, true);
        if let Value::Object(fields) = &mut level {
            let mut inputs = walk.exported_inputs(def);
            let mut outputs = walk.exported_outputs(def);
            let mut parameters = walk.exported_parameters(def);
            self.presentation(name, ExportKind::Input, &mut inputs);
            self.presentation(name, ExportKind::Output, &mut outputs);
            self.presentation(name, ExportKind::Parameter, &mut parameters);
            fields.insert("inputs".to_owned(), inputs);
            fields.insert("outputs".to_owned(), outputs);
            fields.insert("parameters".to_owned(), parameters);
        }
        level
    }

    /// M2.13-2 (`docs/ui-protocol.md` "graph"): each export of `kind` of
    /// composite `name` in `list` (`graph`'s, in name order) given `order`,
    /// its place among the composite's exports of that kind as the file
    /// writes them, and its `group` when the file names one. Presentation
    /// only, for the schematic; read from the file's spans.
    fn presentation(&self, name: &str, kind: ExportKind, list: &mut Value) {
        let Some(spans) = self.spans.composites.get(name) else {
            return;
        };
        let mut written: Vec<&crate::locate::ExportSpans> =
            spans.exports.iter().filter(|e| e.kind == kind).collect();
        written.sort_by_key(|e| e.key.start);
        let Value::Array(entries) = list else {
            return;
        };
        for entry in entries {
            let Value::Object(fields) = entry else {
                continue;
            };
            let at = written
                .iter()
                .position(|e| fields.get("name").and_then(Value::as_str) == Some(e.name.as_str()));
            if let Some(at) = at {
                fields.insert("order".to_owned(), json!(at));
                if let Some(group) = &written[at].group {
                    fields.insert("group".to_owned(), json!(group));
                }
            }
        }
    }

    /// The module types an instance can be added from (`docs/ui-protocol.md`
    /// "modules"): `registry`'s primitive types, then the project's
    /// composites and the built-in library's ([`library_modules`], with
    /// `library: true` and, on a validation reference, `reference_for`),
    /// each in name order, with their ports and parameters as `graph` gives
    /// an instance's, without `address` (there is no instance).
    pub fn modules(&self, registry: &Registry) -> Value {
        let unaddressed = |mut value: Value| {
            if let Value::Object(fields) = &mut value {
                fields.remove("address");
            }
            value
        };
        let primitives: Vec<Value> = registry
            .iter()
            .map(|t| {
                let d = &t.descriptor;
                let mut primitive = json!({
                    "module": d.type_name,
                    "composite": false,
                    "description": d.doc,
                    "ports": d.ports.iter()
                        .map(|p| unaddressed(port_json(p.name, "", p.direction, Some(Endpoint::Port(p)))))
                        .collect::<Vec<_>>(),
                    "parameters": d.parameters.iter()
                        .map(|p| unaddressed(parameter_json(p, p.name, "")))
                        .collect::<Vec<_>>(),
                });
                // ADR 0027 §1: the palette group, only when the type has one.
                if let (Some(category), Value::Object(fields)) = (d.category, &mut primitive) {
                    fields.insert("category".to_owned(), json!(category));
                }
                primitive
            })
            .collect();
        let walk = self.walk(registry, BTreeMap::new());
        let mut composites: Vec<Value> = self
            .composites
            .iter()
            // A discrete device slot's composite is the slot's, never added.
            .filter(|def| !crate::device::is_discrete_composite(&def.name))
            .map(|def| {
                let (ports, parameters) = walk.interface(def, &|_| String::new());
                let mut entry = json!({
                    "module": def.name,
                    "composite": true,
                    // The file's `[composite] description`, else null.
                    "description": self.description(&def.name),
                    "ports": ports.into_iter().map(unaddressed).collect::<Vec<_>>(),
                    "parameters": parameters.into_iter().map(unaddressed).collect::<Vec<_>>(),
                    // The add browser's schematic preview: its inside as `graph` gives a composite's.
                    "inside": self.composite_level(&walk, def, ""),
                });
                // ADR 0037, editable insides: a slot's own inside says whose (only that slot loads it).
                let owner = self
                    .spans
                    .composites
                    .get(&def.name)
                    .and_then(|s| s.inside_of.clone());
                if let (Some(owner), Value::Object(fields)) = (owner, &mut entry) {
                    fields.insert("inside_of".to_owned(), json!(owner));
                }
                // ADR 0027 §1: its category, only when the file names one.
                if let (Some(category), Value::Object(fields)) =
                    (self.category(&def.name), &mut entry)
                {
                    fields.insert("category".to_owned(), json!(category));
                }
                entry
            })
            .collect();
        // ADR 0027 §6: the palette groups by category and library. The
        // built-in library always loads (signal-lib's tests), so a failure
        // here only leaves it out.
        composites.extend(library_entries(registry, true).unwrap_or_default());
        json!({"primitives": primitives, "composites": composites})
    }

    fn walk<'a>(
        &'a self,
        registry: &'a Registry,
        converters: BTreeMap<(String, String), Value>,
    ) -> Walk<'a> {
        let mut instances = BTreeMap::new();
        let (mut outputs, mut inputs, mut parameters) =
            (ByExport::new(), ByExport::new(), ByExport::new());
        let library = self.library.iter().map(|l| &l.def);
        for def in std::iter::once(&self.root)
            .chain(&self.composites)
            .chain(library.clone())
        {
            let name = def.name.as_str();
            let by_name = def.instances.iter().map(|i| (i.name.as_str(), i));
            instances.insert(name, by_name.collect());
            for e in &def.exports.outputs {
                let all: &mut Vec<_> = outputs.entry((name, e.name.as_str())).or_default();
                all.push(e.from.as_str());
            }
            for e in &def.exports.inputs {
                let all: &mut Vec<_> = inputs.entry((name, e.name.as_str())).or_default();
                all.push(e.to.as_slice());
            }
            for e in &def.exports.parameters {
                let all: &mut Vec<_> = parameters.entry((name, e.name.as_str())).or_default();
                all.push(e.to.as_slice());
            }
        }
        Walk {
            project: self,
            registry,
            by_name: self
                .composites
                .iter()
                .chain(library)
                .map(|c| (c.name.as_str(), c))
                .collect(),
            instances,
            outputs,
            inputs,
            parameters,
            converters,
            slots: BTreeMap::new(),
            generated: BTreeMap::new(),
        }
    }

    /// Whether the project or one of its composites has a slot.
    pub(crate) fn has_slots(&self) -> bool {
        std::iter::once(&self.spans.root)
            .chain(self.spans.composites.values())
            .any(|d| d.contents.values().any(|c| c.slot.is_some()))
    }

    /// The spans of definition `def` (the root's or a composite's).
    fn def_spans(&self, def: &CompositeDef) -> Option<&DefSpans> {
        if def.name.is_empty() {
            Some(&self.spans.root)
        } else {
            self.spans.composites.get(&def.name)
        }
    }

    /// `def`'s entries in source order: its instances, and its empty slots
    /// where the file writes them.
    fn written_order<'a>(&'a self, def: &'a CompositeDef) -> Vec<Written<'a>> {
        let mut entries: Vec<(usize, Written<'a>)> = self
            .in_source_order(def)
            .into_iter()
            .enumerate()
            .map(|(i, instance)| {
                let at = self
                    .def_spans(def)
                    .and_then(|s| s.instances.get(&instance.name))
                    .map_or(usize::MAX - 1_000_000 + i, |s| s.key.start);
                (at, Written::Instance(instance))
            })
            .collect();
        if let Some(spans) = self.def_spans(def) {
            for (name, content) in &spans.contents {
                let planned = def.instances.iter().any(|i| i.name == *name);
                if content.slot.is_some() && !planned {
                    let at = spans
                        .instances
                        .get(name)
                        .map_or(usize::MAX, |s| s.key.start);
                    entries.push((at, Written::EmptySlot(name.as_str())));
                }
            }
        }
        entries.sort_by_key(|(at, _)| *at);
        entries.into_iter().map(|(_, w)| w).collect()
    }

    /// `def`'s instances in source order.
    fn in_source_order<'a>(&self, def: &'a CompositeDef) -> Vec<&'a signal_graph::InstanceDef> {
        let spans = if def.name.is_empty() {
            Some(&self.spans.root)
        } else {
            self.spans.composites.get(&def.name)
        };
        let mut instances: Vec<_> = def.instances.iter().collect();
        instances.sort_by_key(|i| {
            spans
                .and_then(|s| s.instances.get(&i.name))
                .map_or(usize::MAX, |s| s.key.start)
        });
        instances
    }
}
