//! The library's modules and their parameters, listed.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use signal_core::{LIBRARY_PREFIX, Registry};

use crate::{Diagnostic, Library, PROJECT_FILE, Project, SourceFile};

/// The exported parameters, in declared order, of the built-in library
/// composite `module` (`lib.<name>`), or `None` when the library has none
/// of that name: what a patch's `instance.add` needs to write an instance of
/// it (`patch::Context::module`).
pub fn library_parameters(module: &str) -> Option<Vec<String>> {
    let name = module.strip_prefix(LIBRARY_PREFIX)?;
    Library::builtin().get(name)?;
    let text = format!(
        "schema_version = 1\n\n[project]\nname = \"library\"\n\n[instances]\nx = {{ module = \"{module}\" }}\n"
    );
    let project = Project::from_sources(vec![SourceFile {
        path: PROJECT_FILE.to_owned(),
        text,
    }])
    .ok()?;
    let found = project.library.iter().find(|l| l.name == module)?;
    Some(
        found
            .def
            .exports
            .parameters
            .iter()
            .map(|e| e.name.clone())
            .collect(),
    )
}

/// The built-in library's composites as `signal modules` lists them (ADR 0027
/// §4), in name order: each one's `module` (`lib.<name>`), `library: true`,
/// its `category`, `description` and content `hash`, and its ports and
/// parameters as an instance of it shows them (the interface `graph` gives an
/// instance), without `address`.
pub fn library_modules(registry: &Registry) -> Result<Vec<Value>, Vec<Diagnostic>> {
    library_entries(registry, false)
}

/// A [`Project::modules`] reply without its composites' `inside`: what
/// `modules` gives unless it is asked for `inside: true` (the Add module
/// browser's schematic preview, `docs/ui-protocol.md` "modules").
pub fn modules_without_inside(mut modules: Value) -> Value {
    if let Some(Value::Array(composites)) = modules.get_mut("composites") {
        for entry in composites.iter_mut() {
            if let Some(fields) = entry.as_object_mut() {
                fields.remove("inside");
            }
        }
    }
    modules
}

/// [`library_modules`], each entry with its `inside` (its level as `graph`
/// gives a composite's) when `inside` is set: the UI protocol's `modules`.
pub(super) fn library_entries(
    registry: &Registry,
    inside: bool,
) -> Result<Vec<Value>, Vec<Diagnostic>> {
    let instances: String = Library::builtin()
        .names()
        .map(|n| format!("{n} = {{ module = \"{LIBRARY_PREFIX}{n}\" }}\n"))
        .collect();
    let text =
        format!("schema_version = 1\n\n[project]\nname = \"library\"\n\n[instances]\n{instances}");
    let project = Project::from_sources(vec![SourceFile {
        path: PROJECT_FILE.to_owned(),
        text,
    }])?;
    let walk = project.walk(registry, BTreeMap::new());
    let unaddressed = |mut value: Value| {
        if let Value::Object(fields) = &mut value {
            fields.remove("address");
        }
        value
    };
    Ok(project
        .library
        .iter()
        .map(|l| {
            let (ports, mut parameters) = walk.interface(&l.def, &|_| String::new());
            // The default is the value the composite sets, where it sets one.
            for parameter in &mut parameters {
                let set = parameter["name"]
                    .as_str()
                    .and_then(|name| l.def.exports.parameters.iter().find(|e| e.name == name))
                    .and_then(|export| export.to.first())
                    .and_then(|target| target.split_once('.'))
                    .and_then(|(instance, key)| {
                        let found = l.def.instances.iter().find(|i| i.name == instance)?;
                        found.parameters.get(key).copied()
                    });
                if let (Some(value), Value::Object(fields)) = (set, parameter) {
                    fields.insert("default".to_owned(), json!(value));
                }
            }
            let mut entry = json!({
                "module": l.name,
                "composite": true,
                "library": true,
                "category": project.category(&l.name),
                "description": project.description(&l.name),
                "hash": l.hash,
                "ports": ports.into_iter().map(unaddressed).collect::<Vec<_>>(),
                "parameters": parameters.into_iter().map(unaddressed).collect::<Vec<_>>(),
            });
            // M2.10-4: a validation reference names its native type, only
            // when it is one (the palette groups these apart, last).
            let reference = l
                .name
                .strip_prefix(LIBRARY_PREFIX)
                .and_then(Library::reference_for);
            if let (Some(native), Value::Object(fields)) = (reference, &mut entry) {
                fields.insert("reference_for".to_owned(), json!(native));
            }
            if let (true, Value::Object(fields)) = (inside, &mut entry) {
                fields.insert(
                    "inside".to_owned(),
                    project.composite_level(&walk, &l.def, ""),
                );
            }
            entry
        })
        .collect())
}
