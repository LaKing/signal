//! Slots and Stacks exported to files, imported and listed.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use signal_project::vendor;
use signal_project::{PROJECT_FILE, Project, transaction};

use super::SLOT_PROJECTS;
use crate::host::Host;
use crate::host::failure::{Failure, fail, fail_with};
use crate::panel_write::sha256_hex;

impl Host {
    /// `slot.projects` (ADR 0037 §7, the Load dialog): the projects a slot
    /// may load from beside this one: its subfolders (`./bass`) and its
    /// sibling folders (`../studio`) that hold a `project.toml`, at most
    /// [`SLOT_PROJECTS`] of each, in name order, each with its `[project]
    /// name` and what it offers (`ports`: its exports, or its sinks'
    /// channels; `settable`: the `set` keys it takes), or, when it does not
    /// load, `error`. Hidden folders and the project's own are left out;
    /// nothing is written.
    /// `slot.export` (ADR 0046 §9, ADR 0051 §10): top-level slot `slot`
    /// saved as a project of its own in the folder `path` (absolute; new,
    /// or empty), as `signal slot-export` saves it. The open project is
    /// only read.
    pub(in crate::host) fn slot_export(&self, message: &Value) -> Result<Value, Failure> {
        let slot = message
            .get("slot")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("bad-message", "slot.export needs `slot`"))?;
        let path = message
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                fail(
                    "bad-message",
                    "slot.export needs `path`, an absolute folder",
                )
            })?;
        let project =
            Project::load(&self.opening.dir).map_err(|e| fail("does-not-load", e.to_string()))?;
        // The files, samples and assets, checked to load and plan on their
        // own (the review of 99b764b).
        let files = signal_project::export::export_project(
            &self.opening.dir,
            &project,
            slot,
            &self.registry,
        )
        .map_err(|e| fail("bad-value", e))?;
        let busy = path.exists()
            && fs::read_dir(&path)
                .map(|mut d| d.next().is_some())
                .unwrap_or(true);
        if busy {
            return Err(fail(
                "bad-value",
                format!("{} exists and is not empty", path.display()),
            ));
        }
        let mut written: Vec<&str> = Vec::new();
        for (relative, content) in &files {
            let full = path.join(relative);
            if let Some(dir) = full.parent() {
                fs::create_dir_all(dir)
                    .map_err(|e| fail("write-failed", format!("{}: {e}", dir.display())))?;
            }
            transaction::write_atomic(&full, content)
                .map_err(|e| fail("write-failed", format!("{}: {e}", full.display())))?;
            written.push(relative);
        }
        Ok(json!({
            "type": "slot.exported",
            "slot": slot,
            "path": path.display().to_string(),
            "written": written,
        }))
    }

    /// `stack.export` (ADR 0051 §10): Stack `stack` of `ui/plane.toml`
    /// saved as a project in the new or empty folder `path` (absolute)
    /// ([`crate::stacks::export_stack`]); the project is only read.
    pub(in crate::host) fn stack_export(&self, message: &Value) -> Result<Value, Failure> {
        let stack = message
            .get("stack")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("bad-message", "stack.export needs `stack`"))?;
        let path = message
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                fail(
                    "bad-message",
                    "stack.export needs `path`, an absolute folder",
                )
            })?;
        let busy = path.exists()
            && fs::read_dir(&path)
                .map(|mut d| d.next().is_some())
                .unwrap_or(true);
        if busy {
            return Err(fail(
                "bad-value",
                format!("{} exists and is not empty", path.display()),
            ));
        }
        let files = crate::stacks::export_stack(&self.opening.dir, stack, &path)
            .map_err(|e| fail("bad-value", e))?;
        // ADR 0056 §1: the samples its patterns read, beside them.
        let samples = signal_project::export::sample_files(
            &self.opening.dir,
            files.iter().map(|(p, t)| (p.as_str(), t.as_str())),
        )
        .map_err(|e| fail("bad-value", e))?;
        let texts = files.iter().map(|(p, t)| (p.as_str(), t.as_bytes()));
        let bytes = samples.iter().map(|(p, b)| (p.as_str(), &b[..]));
        let mut written: Vec<&str> = Vec::new();
        for (relative, content) in texts.chain(bytes) {
            let full = path.join(relative);
            if let Some(dir) = full.parent() {
                fs::create_dir_all(dir)
                    .map_err(|e| fail("write-failed", format!("{}: {e}", dir.display())))?;
            }
            transaction::write_atomic(&full, content)
                .map_err(|e| fail("write-failed", format!("{}: {e}", full.display())))?;
            written.push(relative);
        }
        Ok(json!({
            "type": "stack.exported",
            "stack": stack,
            "path": path.display().to_string(),
            "written": written,
        }))
    }

    /// `stack.import` (ADR 0051 §10): the Stack project in folder `path`
    /// copied in as a new Stack ([`crate::stacks::import_stack`]) by
    /// `signal vendor`'s all-or-nothing writer, while `project.toml` is
    /// the version `base` names.
    pub(in crate::host) fn stack_import(&mut self, message: &Value) -> Result<Value, Failure> {
        let path = message
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                fail(
                    "bad-message",
                    "stack.import needs `path`, an absolute folder",
                )
            })?;
        let base = message.get("base").and_then(Value::as_str).ok_or_else(|| {
            fail(
                "bad-message",
                "stack.import needs `base`, the SHA-256 of project.toml",
            )
        })?;
        let now = signal_project::read_regular(self.opening.dir.join(PROJECT_FILE))
            .ok()
            .map(|bytes| sha256_hex(&bytes));
        if now.as_deref() != Some(base) {
            return Err(fail_with(
                "conflict",
                format!("{PROJECT_FILE} changed since the version the import names"),
                json!({"file": PROJECT_FILE, "base": now}),
            ));
        }
        let (copies, edits, stack) = crate::stacks::import_stack(&self.opening.dir, &path)
            .map_err(|e| fail("bad-value", e))?;
        let library = signal_project::Library::builtin();
        let prepared =
            vendor::Prepared::new(&self.opening.dir, copies, edits, (&path, &stack), library)
                .map_err(|e| fail("does-not-load", e.to_string()))?;
        if let Some(file) = prepared.paths().find(|file| self.linked_file(file)) {
            return Err(fail(
                "write-failed",
                format!("nothing was imported: {file} is reached through a link"),
            ));
        }
        let written = vendor::write(&self.opening.dir, prepared, library)
            .map_err(|e| fail("write-failed", e.to_string()))?;
        if self.run.is_none() {
            self.push_graph(false);
        }
        Ok(json!({
            "type": "stack.imported",
            "stack": stack,
            "copied": written.copied,
            "rewritten": written.rewritten,
        }))
    }

    /// `slot.import` (ADR 0051 §10, Link): the `slot.add` op that adds a
    /// slot loading the project in folder `path` (absolute), written
    /// relative to the open project, its interface the project's exports
    /// (auto ports), named `name` or after the project (`_2`, … while
    /// taken). Nothing is written: the page sends the op as a `patch`, so
    /// it is undone like any.
    pub(in crate::host) fn slot_import(&self, message: &Value) -> Result<Value, Failure> {
        let path = message
            .get("path")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| {
                fail(
                    "bad-message",
                    "slot.import needs `path`, an absolute folder",
                )
            })?;
        let project = Project::load(&path).map_err(|e| fail("does-not-load", e.to_string()))?;
        let own = fs::canonicalize(&self.opening.dir).unwrap_or_else(|_| self.opening.dir.clone());
        let target = fs::canonicalize(&path).unwrap_or(path.clone());
        if target == own {
            return Err(fail("bad-value", "a project cannot hold itself"));
        }
        let load = crate::stacks::relative_folder(&own, &target).ok_or_else(|| {
            fail(
                "bad-value",
                "the folder cannot be written relative to the project",
            )
        })?;
        let text = project
            .files
            .iter()
            .find(|f| f.path == PROJECT_FILE)
            .map(|f| f.text.clone())
            .unwrap_or_default();
        let table: toml::Table = text.parse().unwrap_or_default();
        let mut interface = serde_json::Map::new();
        if let Some(exports) = table.get("exports").and_then(toml::Value::as_table) {
            for role in ["inputs", "outputs", "parameters"] {
                if let Some(ports) = exports.get(role).and_then(toml::Value::as_table) {
                    let ports: serde_json::Map<String, Value> =
                        ports.keys().map(|k| (k.clone(), json!({}))).collect();
                    if !ports.is_empty() {
                        interface.insert(role.to_owned(), Value::Object(ports));
                    }
                }
            }
        }
        let own_project = Project::load(&self.opening.dir).ok();
        let taken = |n: &str| {
            own_project.as_ref().is_some_and(|p| {
                p.files.iter().any(|f| {
                    f.path == PROJECT_FILE
                        && f.text
                            .parse::<toml::Table>()
                            .ok()
                            .and_then(|t| t.get("instances").and_then(|i| i.get(n)).cloned())
                            .is_some()
                })
            })
        };
        let base = match message.get("name").and_then(Value::as_str) {
            Some(name) => name.to_owned(),
            None => {
                let slug: String = project
                    .name
                    .to_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect();
                let slug = slug.trim_matches('_').to_owned();
                if slug.starts_with(|c: char| c.is_ascii_lowercase()) {
                    slug
                } else {
                    format!("p_{slug}")
                }
            }
        };
        let name = std::iter::once(base.clone())
            .chain((2..).map(|n| format!("{base}_{n}")))
            .find(|n| !taken(n))
            .unwrap_or(base);
        Ok(json!({
            "type": "slot.import",
            "name": name,
            "op": {"op": "slot.add", "name": name, "slot": Value::Object(interface), "load": load},
        }))
    }

    pub(in crate::host) fn slot_projects(&self) -> Result<Value, Failure> {
        if self.app.as_ref().is_some_and(|m| !m.opened) {
            return Err(fail("no-project", "open a project folder first"));
        }
        let own = fs::canonicalize(&self.opening.dir).unwrap_or_else(|_| self.opening.dir.clone());
        let folders = |dir: &Path, prefix: &str| -> Vec<(String, PathBuf)> {
            let mut found: Vec<(String, PathBuf)> = fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let path = entry.path();
                    let plain = !name.starts_with('.')
                        && !name.contains(['"', '\\', '\n'])
                        && path.join(PROJECT_FILE).is_file();
                    let other = fs::canonicalize(&path).is_ok_and(|p| p != own);
                    (plain && other).then(|| (format!("{prefix}{name}"), path))
                })
                .collect();
            found.sort();
            found.truncate(SLOT_PROJECTS);
            found
        };
        let mut candidates = folders(&self.opening.dir, "./");
        match &self.opening.document {
            // A document's neighbours are its file's, not its working
            // folder's (other documents'); a Save copies in what it links.
            Some(document) => {
                let beside = document.file().parent().map(|p| folders(p, ""));
                candidates.extend(beside.into_iter().flatten().filter_map(|(_, path)| {
                    let to = fs::canonicalize(&path).ok()?;
                    Some((crate::stacks::relative_folder(&own, &to)?, path))
                }));
            }
            None => {
                if let Some(parent) = own.parent() {
                    candidates.extend(folders(parent, "../"));
                }
            }
        }
        let projects: Vec<Value> = candidates
            .into_iter()
            .map(|(load, path)| match Project::load(&path) {
                Ok(project) => {
                    let names = signal_project::project_content(&project, &self.registry);
                    json!({
                        "load": load,
                        "name": project.name,
                        "ports": names.as_ref().map(|n| json!(n.ports)),
                        "settable": names.as_ref().map(|n| json!(n.settable)),
                    })
                }
                Err(error) => json!({
                    "load": load,
                    "name": null,
                    "error": error.to_string().lines().next().unwrap_or("does not load").to_owned(),
                }),
            })
            .collect();
        Ok(json!({"type": "slot.projects", "projects": projects}))
    }
}
