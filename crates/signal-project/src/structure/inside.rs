//! What a slot or a built module shows of its inside.

use std::collections::BTreeMap;

use serde_json::{Map, Value, json};
use signal_core::{Direction, ParameterDescriptor};

use super::{ByExport, Endpoint, Walk};
use crate::slot::{Role, SlotResolution};
use crate::{PROJECT_FILE, Project, SourceFile};

/// The first target of the first export `key` in `all`.
pub(super) fn first_target<'a>(
    all: &ByExport<'a, &'a [String]>,
    key: (&str, &str),
) -> Option<&'a str> {
    all.get(&key)?.first()?.first().map(String::as_str)
}

/// A port as `describe` gives it (`name`, `direction`, `shape`, `rate`,
/// `kind`, `unit`, `range`) with its `address`; an export takes the shape of
/// what it reaches, and one that reaches a parameter is a signal input.
pub(super) fn port_json(
    name: &str,
    address: &str,
    direction: Direction,
    found: Option<Endpoint>,
) -> Value {
    let mut value = match found {
        Some(Endpoint::Port(p)) => serde_json::to_value(p).unwrap_or(Value::Null),
        Some(Endpoint::Parameter(p)) => json!({
            "shape": "signal", "rate": p.rate, "kind": p.kind, "unit": p.unit, "range": p.range,
        }),
        None => json!({"shape": null, "rate": null, "kind": null, "unit": null, "range": null}),
    };
    if let Value::Object(fields) = &mut value {
        fields.insert("name".to_owned(), json!(name));
        fields.insert("direction".to_owned(), json!(direction));
        fields.insert("address".to_owned(), json!(address));
    }
    value
}

pub(super) fn parameter_json(p: &ParameterDescriptor, name: &str, address: &str) -> Value {
    let mut value = serde_json::to_value(p).unwrap_or(Value::Null);
    if let Value::Object(fields) = &mut value {
        fields.insert("name".to_owned(), json!(name));
        fields.insert("address".to_owned(), json!(address));
    }
    value
}

pub(super) fn with_targets(mut value: Value, key: &str, targets: Value) -> Value {
    if let Value::Object(fields) = &mut value {
        fields.insert(key.to_owned(), targets);
    }
    value
}

/// ADR 0037, editable insides: what a slot's inside is in `graph`.
pub(super) enum InsideOf {
    /// Its own inside, this composite (a level of `graph.composites`).
    Own(String),
    /// Not its own yet: shown read-only at `key` (`graph.insides`), made
    /// on the first edit as `name` (`make`: `empty`, `copy` or `wrap`);
    /// `source` is `None` for a project composite (its definition is
    /// shown).
    Preview {
        key: String,
        make: &'static str,
        name: String,
        source: Option<crate::inside::Source>,
    },
    /// No inside to show: why.
    Closed(String),
}

impl InsideOf {
    /// The `inside` field of a slot box: `{level, own, make?, name?, reason?}`.
    pub(super) fn json(&self) -> Value {
        match self {
            InsideOf::Own(name) => json!({"level": name, "own": true, "name": name}),
            InsideOf::Preview {
                key, make, name, ..
            } => json!({"level": key, "own": false, "make": make, "name": name}),
            InsideOf::Closed(reason) => json!({"level": null, "own": false, "reason": reason}),
        }
    }
}

impl Walk<'_> {
    /// What slot `slot` at `level` (loading `load`) has as an inside.
    pub(super) fn inside_of(&self, level: &str, slot: &str, load: Option<&str>) -> InsideOf {
        use crate::inside::{self, Source};
        let files = &self.project.files;
        let key = inside::preview_key(level, slot);
        let name = || inside::default_name(level, slot, &|n| inside::taken(files, n));
        let Some(load) = load else {
            return InsideOf::Preview {
                key,
                make: "empty",
                name: name(),
                source: Some(Source::Empty),
            };
        };
        if crate::is_project_path(load) {
            return InsideOf::Closed(
                "a project in a slot is edited in its own folder: a slot's own copy of a project is not made".to_owned(),
            );
        }
        if let Some(text) = inside::composite_file(files, load) {
            if inside::owner_of(&text).as_deref() == Some(inside::owner(level, slot).as_str()) {
                return InsideOf::Own(load.to_owned());
            }
            return InsideOf::Preview {
                key,
                make: "copy",
                name: name(),
                source: Some(Source::Composite(text)),
            };
        }
        match inside::source(files, load, self.registry) {
            Some(source @ Source::Composite(_)) => InsideOf::Preview {
                key,
                make: "copy",
                name: name(),
                source: Some(source),
            },
            Some(source @ Source::Primitive { .. }) => InsideOf::Preview {
                key,
                make: "wrap",
                name: name(),
                source: Some(source),
            },
            _ => InsideOf::Closed(format!("`{load}` names no module")),
        }
    }

    /// The read-only insides of the slots that have none of their own yet,
    /// by key (`graph.insides`), each with the slot's interface on its
    /// frame; a slot's own inside in `composites` gets that frame too.
    pub(super) fn insides(&self, composites: &mut Map<String, Value>) -> Map<String, Value> {
        let mut previews = Map::new();
        for (key, resolution) in &self.slots {
            let Some((level, slot)) = key.rsplit_once('/') else {
                continue;
            };
            if !level.is_empty() && !composites.contains_key(level) {
                continue;
            }
            let matched = |port: &str| {
                resolution
                    .matches
                    .iter()
                    .find(|m| m.port == port)
                    .and_then(|m| m.content.clone())
            };
            // ADR 0044 §7: inside a polyphonic slot, its generated level,
            // read-only (it is no text): the allocator, the unpacks, the
            // voices and the sums. A voice opens into the content, the one
            // definition every voice shares.
            if let Some(voices) = &resolution.voices
                && let Some(def) = self.generated.get(&voices.definition)
            {
                let interface = &resolution.interface;
                let through = |port: &str| -> Option<String> {
                    let declared = interface.port(port)?;
                    match declared.voice {
                        Some(crate::slot::Voice::Alloc) => Some(port.to_owned()),
                        Some(crate::slot::Voice::Each) => None,
                        _ => matched(port),
                    }
                };
                let mut inside = self.project.composite_level(self, def, "");
                slot_frame(&mut inside, interface, &through, key);
                if let Value::Object(fields) = &mut inside {
                    fields.insert("generated".to_owned(), json!(true));
                    fields.insert("voices".to_owned(), json!(voices));
                }
                previews.insert(crate::inside::preview_key(level, slot), inside);
                continue;
            }
            match self.inside_of(level, slot, resolution.load.as_deref()) {
                InsideOf::Own(name) => {
                    if let Some(inside) = composites.get_mut(&name) {
                        slot_frame(inside, &resolution.interface, &matched, key);
                    }
                }
                InsideOf::Preview {
                    key: at,
                    name,
                    source,
                    ..
                } => {
                    // What `slot.inside` would write, so the preview is the copy:
                    // its exports named after the slot's ports.
                    let built = source
                        .as_ref()
                        .and_then(|source| self.preview(slot, &name, source, resolution))
                        .map(|mut inside| {
                            slot_frame(
                                &mut inside,
                                &resolution.interface,
                                &|p: &str| Some(p.to_owned()),
                                key,
                            );
                            inside
                        });
                    // A project composite that cannot be read alone (it includes a
                    // project): its own level, framed through the match.
                    let inside = built.or_else(|| {
                        resolution
                            .load
                            .as_deref()
                            .and_then(|load| self.by_name.get(load))
                            .map(|def| {
                                let mut inside = self.project.composite_level(self, def, "");
                                slot_frame(&mut inside, &resolution.interface, &matched, key);
                                inside
                            })
                    });
                    if let Some(inside) = inside {
                        previews.insert(at, inside);
                    }
                }
                InsideOf::Closed(_) => {}
            }
        }
        previews
    }

    /// The level the own inside `name` of slot `slot` at `level` would be,
    /// made from `source` as `slot.inside` makes it.
    fn preview(
        &self,
        slot: &str,
        name: &str,
        source: &crate::inside::Source,
        resolution: &SlotResolution,
    ) -> Option<Value> {
        use crate::inside;
        let matched: Vec<inside::Matched> = resolution
            .matches
            .iter()
            .filter_map(|m| {
                Some(inside::Matched {
                    port: m.port.clone(),
                    role: m.role,
                    content: m.content.clone()?,
                })
            })
            .collect();
        let names = resolution
            .interface
            .ports
            .iter()
            .map(|p| p.name.clone())
            .collect();
        // Read beside the project's other files (the composites and patterns
        // a copy names), under a top-level slot of its name that loads it.
        let text = inside::text(name, &inside::owner("", slot), source, &matched, &names).ok()?;
        let host = format!(
            "schema_version = 1\n\n[project]\nname = \"inside\"\n\n[instances]\n{slot} = {{ slot = {{}}, load = \"{name}\" }}\n"
        );
        let path = format!("{}/{name}.toml", crate::COMPOSITES);
        let mut files: Vec<SourceFile> = self
            .project
            .files
            .iter()
            .filter(|f| f.path != PROJECT_FILE && f.path != path)
            .cloned()
            .collect();
        files.push(SourceFile {
            path: PROJECT_FILE.to_owned(),
            text: host,
        });
        files.push(SourceFile { path, text });
        // In the project's folder, so a composite that includes a project reads.
        let project = match &self.project.content.dir {
            Some(dir) => Project::from_sources_in(files, dir).ok()?,
            None => Project::from_sources(files).ok()?,
        };
        let walk = project.walk(self.registry, BTreeMap::new());
        let def = project.composites.iter().find(|c| c.name == name)?;
        Some(project.composite_level(&walk, def, ""))
    }
}

/// `level` (a composite's, as `graph` gives it) with slot `key`'s interface
/// on its frame (ADR 0037, editable insides): its `inputs`, `outputs` and
/// `parameters` are the interface's ports in its order, each with the
/// targets of the export it matches (`matched`: the content's name of a
/// slot port; `export` when it differs), or none (`unmatched`); and
/// `slot`, the slot's key.
fn slot_frame(
    level: &mut Value,
    interface: &crate::slot::Interface,
    matched: &dyn Fn(&str) -> Option<String>,
    key: &str,
) {
    let Value::Object(fields) = level else {
        return;
    };
    let take = |field: &str| {
        fields
            .get(field)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let lists = [take("inputs"), take("outputs"), take("parameters")];
    let mut framed: [Vec<Value>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for port in &interface.ports {
        let at = match port.role {
            Role::Input => 0,
            Role::Output => 1,
            Role::Parameter => 2,
        };
        let content = matched(&port.name);
        let found = content.as_deref().and_then(|c| {
            lists[at]
                .iter()
                .find(|e| e["name"].as_str() == Some(c))
                .cloned()
        });
        let mut value = found.unwrap_or_else(|| {
            let shape = serde_json::to_value(port)
                .ok()
                .and_then(|v| v.get("shape").cloned());
            match port.role {
                Role::Parameter => json!({"name": port.name, "to": [], "unmatched": true}),
                Role::Input => json!({
                    "name": port.name, "address": port.name, "direction": "in", "shape": shape,
                    "rate": port.rate, "kind": port.kind, "unit": port.unit, "range": null,
                    "to": [], "unmatched": true,
                }),
                Role::Output => json!({
                    "name": port.name, "address": port.name, "direction": "out", "shape": shape,
                    "rate": port.rate, "kind": port.kind, "unit": port.unit, "range": null,
                    "from": null, "unmatched": true,
                }),
            }
        });
        if let Value::Object(entry) = &mut value {
            entry.insert("name".to_owned(), json!(port.name));
            if let Some(content) = content.filter(|c| *c != port.name)
                && !entry.contains_key("unmatched")
            {
                entry.insert("export".to_owned(), json!(content));
            }
            entry.insert("order".to_owned(), json!(framed[at].len()));
            match &port.group {
                Some(group) => {
                    entry.insert("group".to_owned(), json!(group));
                }
                None => {
                    entry.remove("group");
                }
            }
        }
        framed[at].push(value);
    }
    // The inside's exports no port of the slot reaches: shown after them
    // (`extra`), so they can be seen, unwired and removed with what they name.
    for (at, list) in lists.iter().enumerate() {
        for entry in list {
            let Some(name) = entry["name"].as_str() else {
                continue;
            };
            let reached = interface
                .ports
                .iter()
                .any(|p| matched(&p.name).as_deref() == Some(name));
            if reached || interface.port(name).is_some() {
                continue;
            }
            let mut value = entry.clone();
            if let Value::Object(fields) = &mut value {
                fields.insert("extra".to_owned(), json!(true));
                fields.insert("order".to_owned(), json!(framed[at].len()));
            }
            framed[at].push(value);
        }
    }
    let [inputs, outputs, parameters] = framed;
    fields.insert("inputs".to_owned(), Value::Array(inputs));
    fields.insert("outputs".to_owned(), Value::Array(outputs));
    fields.insert("parameters".to_owned(), Value::Array(parameters));
    fields.insert("slot".to_owned(), json!(key));
}
