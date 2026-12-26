//! A project as content (ADR 0035): projects included as instances
//! (`drums = { project = "../studio" }`) or loaded into slots (ADR 0037).
//!
//! An included project is read and checked by every rule, in its own
//! folder, then **qualified**: its definitions are renamed
//! `<id>/<name>` (its root `<id>/project.toml`), where the id is its
//! canonical folder, so they never collide with the host's composites, with
//! `lib.` ones or with another project's, and two instances of one project
//! share them. Its files, spans and patterns are merged into the host's, so
//! a diagnostic is located in the included file, named relative to the
//! host's folder (`../studio/composites/kick909.toml:7:3`).
//!
//! The including instance becomes an ordinary composite instance of the
//! qualified root and a **scope root** (`signal_graph::ScopeDef`) with the
//! include's seed: the graph and the engine know nothing else. When the plan
//! is built, every sink inside an include is planned as its tap
//! (`Registry::sink_tap`, ADR 0035 §3), and a root without `[exports]
//! outputs` exports its sink's channels (`l`, `r`) from the tap.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use signal_core::Registry;
use signal_graph::CompositeDef;

use crate::diagnostic::Diagnostic;
use crate::library::is_library_file;
use crate::{PROJECT_FILE, Project, SourceFile, is_project_path, read_sources};

mod content;
mod merge;

/// Includes and project loads nest this deep at most (ADR 0035 §8): a
/// guard, not a semantic limit.
pub const MAX_DEPTH: usize = 8;

/// File indices at or above this are an included project's files (in
/// [`Content::files`]); below it, the project's own, then its library's.
pub(crate) const INCLUDED: usize = usize::MAX / 4;

/// One instance that includes a project, or a slot that loads one.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    /// The definition naming it (`""`: the project root).
    pub(crate) def: String,
    /// Its instance name.
    pub(crate) instance: String,
    /// The path as written.
    pub(crate) written: String,
    /// The project's canonical folder.
    pub(crate) canonical: PathBuf,
    /// The seed scope: the entry's `seed`, else the project's own.
    pub(crate) seed: u64,
    /// Whether it is a slot's `load`.
    pub(crate) slot: bool,
    /// Its `set` overrides (`"<inner>.<parameter>"`, value); with any, the
    /// instance plays a copy of the root with them applied, named here.
    pub(crate) set: Vec<(String, f64)>,
    /// Where each `set` key is written: its file and offset.
    pub(crate) set_at: Vec<(usize, usize)>,
    /// The copy's definition name, when `set` is not empty.
    pub(crate) variant: Option<String>,
}

/// A project included directly.
#[derive(Clone)]
pub(crate) struct Included {
    /// The project, qualified.
    pub(crate) project: Box<Project>,
    /// Its folder relative to the including project's (`../studio`).
    pub(crate) shown: String,
}

/// What a project's includes bring.
#[derive(Clone, Default)]
pub(crate) struct Content {
    /// The project's own canonical folder, when it was loaded from one.
    pub(crate) dir: Option<PathBuf>,
    /// The project's qualifier, when it is itself included.
    pub(crate) id: Option<String>,
    /// Every entry of the project's own files, in definition then instance
    /// order.
    pub(crate) entries: Vec<Entry>,
    /// The projects included directly, by canonical folder.
    pub(crate) projects: BTreeMap<PathBuf, Included>,
    /// Every definition the includes bring, qualified, sinks as written:
    /// their roots and composites, the `set` copies, and their own
    /// includes'. In the order merged; no name twice.
    pub(crate) defs: Vec<CompositeDef>,
    /// Their files, named relative to this project's folder: file index
    /// [`INCLUDED`]` + i` is `files[i]`.
    pub(crate) files: Vec<SourceFile>,
    /// The qualifiers of every project included, at any depth, and this
    /// project's own when it is included.
    pub(crate) ids: Vec<String>,
    /// Warnings found while loading (an absolute path), shown with the
    /// plan's warnings.
    pub(crate) warnings: Vec<Diagnostic>,
}

/// An included project as `describe` and the manifest show it (ADR 0035
/// §8, §13).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct IncludeInfo {
    /// The including instance: `drums`, or `<composite>.<instance>` for one
    /// inside a project composite.
    pub key: String,
    /// The path as written.
    pub path: String,
    /// Whether it is a slot's `load`.
    pub slot: bool,
    /// The included project's `[project] name`.
    pub name: String,
    /// Its seed scope.
    pub seed: u64,
    /// The rate it is written for (`[project] sample_rate`).
    pub sample_rate: u32,
}

impl IncludeInfo {
    /// ADR 0035 §8: the note when the include plays at another rate than
    /// it is written for; never an error.
    pub fn rate_note(&self, rate: u32) -> Option<String> {
        (self.sample_rate != rate).then(|| {
            format!(
                "{} is written for {} Hz and plays at {rate} Hz here",
                self.name, self.sample_rate
            )
        })
    }
}

/// The including instance's key: `drums`, or `<composite>.<instance>`.
fn key(def: &str, instance: &str) -> String {
    if def.is_empty() {
        instance.to_owned()
    } else {
        format!("{def}.{instance}")
    }
}

/// ADR 0035 §7: the folder an include written `written` in a file of the
/// folder `dir` plays from: the folder it names, or a `.signal` file's
/// unpacked copy ([`crate::archive::unpacked_include`]); `None` for an
/// archive that does not unpack.
pub fn include_folder(dir: &Path, written: &str) -> Option<PathBuf> {
    if written.ends_with(".signal") {
        crate::archive::unpacked_include(&dir.join(written)).ok()
    } else {
        Some(dir.join(written))
    }
}

/// `text`, the file of definition `def`, with the `project` (or a slot's
/// `load`) value of each instance whose key is in `folders` set to its
/// folder there; `None` when nothing changes.
fn rewrite_includes(text: &str, def: &str, folders: &BTreeMap<String, String>) -> Option<String> {
    let mut document = text.parse::<toml_edit::DocumentMut>().ok()?;
    let instances = document
        .get_mut("instances")
        .and_then(toml_edit::Item::as_table_like_mut)?;
    let mut changed = false;
    for (instance, entry) in instances.iter_mut() {
        let Some(at) = folders.get(&key(def, instance.get())) else {
            continue;
        };
        let Some(entry) = entry.as_table_like_mut() else {
            continue;
        };
        let name = if entry.get("project").is_some() {
            "project"
        } else {
            "load"
        };
        let Some(value) = entry.get_mut(name).and_then(toml_edit::Item::as_value_mut) else {
            continue;
        };
        if value.as_str() == Some(at.as_str()) {
            continue;
        }
        let decor = value.decor().clone();
        *value = toml_edit::Value::from(at.as_str());
        *value.decor_mut() = decor;
        changed = true;
    }
    changed.then(|| document.to_string())
}

/// `path` with `.` and `a/..` removed, lexically (`../a/../b` is `../b`).
fn normalize(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else {
        joined
    }
}

/// `to` relative to `from`, both canonical folders, with `/` separators.
fn relative(from: &Path, to: &Path) -> String {
    let from: Vec<Component> = from.components().collect();
    let to: Vec<Component> = to.components().collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = vec!["..".to_owned(); from.len() - common];
    parts.extend(
        to[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    }
}

/// A file of an included project, named from the including project's
/// folder; a library file keeps its name.
fn shown_path(shown: &str, path: &str) -> String {
    if is_library_file(path) {
        path.to_owned()
    } else {
        normalize(&format!("{shown}/{path}"))
    }
}

/// `diagnostics` of a project at `shown`, named from the including folder.
pub(crate) fn reroot(shown: &str, diagnostics: Vec<Diagnostic>) -> Vec<Diagnostic> {
    diagnostics
        .into_iter()
        .map(|d| Diagnostic {
            file: shown_path(shown, &d.file),
            ..d
        })
        .collect()
}

/// A project's canonical folder, for a cycle's chain (ADR 0035 §8).
fn folder_name(path: &Path) -> String {
    path.display().to_string()
}

/// The root definition name of the project qualified `id`.
pub(crate) fn root_name(id: &str) -> String {
    format!("{id}/{PROJECT_FILE}")
}

/// Whether `name` is an included project's root (or a `set` copy of one).
pub fn is_root(name: &str) -> bool {
    name.ends_with(&format!("/{PROJECT_FILE}")) || name.contains(&format!("/{PROJECT_FILE}@"))
}

impl Project {
    /// ADR 0035 §2–3, ADR 0037: the definitions the project's includes and
    /// project-loaded slots bring, qualified, as the plan uses them (sinks
    /// planned as their taps): what a slot's `module` names when it loads a
    /// project.
    pub fn content_definitions(&self, registry: &Registry) -> Vec<CompositeDef> {
        self.tapped(registry, &mut Vec::new())
    }
}

impl Project {
    /// ADR 0037 §3: the library interface templates this project's slots
    /// (and its includes') start from, with their text hashes: the
    /// manifest's `library_interface_hashes`. Empty without one.
    pub fn library_interface_hashes(&self) -> BTreeMap<String, String> {
        let defs = std::iter::once(&self.spans.root).chain(self.spans.composites.values());
        defs.flat_map(|d| d.contents.values())
            .filter_map(|c| c.slot.as_ref()?.interface.as_ref()?.from.clone())
            .filter_map(|from| {
                let name = from.strip_prefix(crate::slot::LIBRARY_TEMPLATE)?;
                Some((from.clone(), signal_lib::interface(name)?.hash()))
            })
            .collect()
    }
}

impl Project {
    /// What `describe` lists of the project's content (ADR 0035 §8, ADR
    /// 0037 §7), when the project plays at `rate`: `{"includes": [...],
    /// "slots": [...]}`, each include with its rate `note` when it plays at
    /// another rate than it is written for, each slot with its resolved
    /// interface, load, match table, dropped wires and unheard outputs.
    /// `null` for a project with neither. Builds the plan only when the
    /// project has slots.
    pub fn content_json(&self, registry: &Registry, rate: u32) -> serde_json::Value {
        let has_slots = std::iter::once(&self.spans.root)
            .chain(self.spans.composites.values())
            .any(|d| d.contents.values().any(|c| c.slot.is_some()));
        let includes = self.includes();
        if includes.is_empty() && !has_slots {
            return serde_json::Value::Null;
        }
        let includes: Vec<serde_json::Value> = includes
            .iter()
            .map(|include| {
                let mut value = serde_json::to_value(include).unwrap_or_default();
                if let (Some(note), Some(fields)) = (include.rate_note(rate), value.as_object_mut())
                {
                    fields.insert("note".to_owned(), serde_json::Value::String(note));
                }
                value
            })
            .collect();
        let slots = if has_slots {
            self.plan(registry).map(|p| p.slots).unwrap_or_default()
        } else {
            Vec::new()
        };
        serde_json::json!({ "includes": includes, "slots": slots })
    }
}

/// ADR 0035 §12, File ▸ Open Included Project: the projects the project in
/// `dir` includes (or loads into slots) from its own files, by the key of
/// the including instance (`<composite>.<instance>` in a composite's file)
/// and the path to open: the folder, or a `.signal` file itself, as
/// written relative to `dir`. In definition then instance order; a path
/// that does not exist is left out.
pub fn includes_to_open(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(files) = read_sources(dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for file in &files {
        let def = if file.path == PROJECT_FILE {
            String::new()
        } else {
            match file
                .path
                .strip_prefix("composites/")
                .and_then(|n| n.strip_suffix(".toml"))
            {
                Some(name) => name.to_owned(),
                None => continue,
            }
        };
        let Ok(table) = toml::from_str::<toml::Table>(&file.text) else {
            continue;
        };
        let Some(instances) = table.get("instances").and_then(toml::Value::as_table) else {
            continue;
        };
        for (instance, entry) in instances {
            let Some(entry) = entry.as_table() else {
                continue;
            };
            let written = entry
                .get("project")
                .and_then(toml::Value::as_str)
                .or_else(|| {
                    entry.get("slot")?;
                    entry
                        .get("load")
                        .and_then(toml::Value::as_str)
                        .filter(|load| is_project_path(load))
                });
            if let Some(written) = written
                && dir.join(written).exists()
            {
                found.push((key(&def, instance), dir.join(written)));
            }
        }
    }
    found
}

/// The projects `files` (a project's `project.toml` and composites) include
/// or load into slots, as written, without loading anything: what `signal
/// pack` cannot pack yet (ADR 0035 §13, phase 4). A file that does not
/// parse names none.
pub fn included_paths(files: &[SourceFile]) -> Vec<String> {
    let mut found = Vec::new();
    for file in files {
        let is_definition = file.path == PROJECT_FILE
            || (file.path.starts_with("composites/") && file.path.ends_with(".toml"));
        if !is_definition {
            continue;
        }
        let Ok(table) = toml::from_str::<toml::Table>(&file.text) else {
            continue;
        };
        let Some(instances) = table.get("instances").and_then(toml::Value::as_table) else {
            continue;
        };
        for entry in instances.values().filter_map(toml::Value::as_table) {
            let path = entry
                .get("project")
                .and_then(toml::Value::as_str)
                .or_else(|| {
                    entry.get("slot")?;
                    entry
                        .get("load")
                        .and_then(toml::Value::as_str)
                        .filter(|load| is_project_path(load))
                });
            if let Some(path) = path
                && !found.iter().any(|p| p == path)
            {
                found.push(path.to_owned());
            }
        }
    }
    found
}
