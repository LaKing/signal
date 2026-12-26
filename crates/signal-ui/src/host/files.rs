//! Reading and writing the project's text files: `file.*`, `panel.*`,
//! `pattern.*`, `slot.projects` and `vendor`.

use std::fs;

use crate::panel_write::sha256_hex;
use serde_json::{Value, json};
use signal_project::transaction;
use signal_project::vendor::{self, VendorError};
use signal_project::{Diagnostic, PROJECT_FILE, Project, located};

use super::Host;
use super::failure::{Failure, fail, fail_with};
use super::writer::WriteCtx;

mod panels;
mod patterns;
mod slots;
#[cfg(test)]
mod tests;

/// ADR 0037 §7: how many project folders `slot.projects` lists of each
/// place (the project's subfolders, its siblings).
const SLOT_PROJECTS: usize = 64;

impl Host {
    /// The file a `file.read` or `file.write` names: `project.toml`,
    /// `composites/<name>.toml` or (ADR 0037 §3) `interfaces/<name>.toml`,
    /// never any other path (`bad-value`).
    fn project_text_file(message: &Value) -> Result<String, Failure> {
        let file = message
            .get("file")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("bad-message", "needs `file`"))?;
        let named = |folder: &str| {
            file.strip_prefix(folder)
                .and_then(|f| f.strip_suffix(".toml"))
                .is_some_and(|name| {
                    name.starts_with(|c: char| c.is_ascii_lowercase())
                        && name
                            .chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                })
        };
        if file == PROJECT_FILE || named("composites/") || named("interfaces/") {
            Ok(file.to_owned())
        } else {
            Err(fail(
                "bad-value",
                format!(
                    "`{file}` is not project.toml, composites/<name>.toml or interfaces/<name>.toml: patterns are pattern.*, panels panel.*, positions schematic.*"
                ),
            ))
        }
    }

    /// `file.read` (M2.12-1, ADR 0029 §2): the text of `project.toml` or a
    /// composite's file and its SHA-256 (the `base` a `file.write` names);
    /// a missing composite reads as `exists: false`.
    pub(super) fn file_read(&self, message: &Value) -> Result<Value, Failure> {
        let file = Self::project_text_file(message)?;
        if self.linked_file(&file) {
            return Err(fail(
                "bad-value",
                format!("{file} is reached through a link: only the project's own files are read"),
            ));
        }
        match signal_project::read_regular_to_string(self.opening.dir.join(&file)) {
            Ok(text) => Ok(json!({
                "type": "file.read",
                "file": file,
                "exists": true,
                "base": sha256_hex(text.as_bytes()),
                "text": text,
            })),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(json!({
                "type": "file.read", "file": file, "exists": false, "base": null, "text": null,
            })),
            Err(error) => Err(fail("bad-value", format!("{file}: {error}"))),
        }
    }

    /// `file.write` (M2.12-1, ADR 0029 §2, operator decision of 2026-10-18):
    /// `text` becomes `project.toml` or `composites/<name>.toml` with the
    /// rules of `patch` and `pattern.write`: never through a link, only when
    /// the file is still the version `base` names (`null`: a composite that
    /// does not exist yet; `conflict` otherwise, with its text), only when the
    /// project with it loads and plans as a reload would (`does-not-load`),
    /// written atomically, and not taken as seen, so the watch applies it live.
    pub(super) fn file_write(&mut self, ctx: &WriteCtx, message: &Value) -> Result<Value, Failure> {
        let file = Self::project_text_file(message)?;
        let text = message
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("bad-message", "file.write needs `text`"))?;
        let base = match message.get("base") {
            Some(Value::String(base)) => Some(base.as_str()),
            None | Some(Value::Null) => None,
            Some(_) => return Err(fail("bad-message", "`base` is a string or null")),
        };
        if self.linked_file(&file) {
            return Err(fail(
                "write-failed",
                format!(
                    "{file} was not written: it is reached through a link, and only the project's own files are written"
                ),
            ));
        }
        let path = self.opening.dir.join(&file);
        let current = || -> Result<Option<String>, Failure> {
            match signal_project::read_regular_to_string(&path) {
                Ok(text) => Ok(Some(text)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(fail("write-failed", format!("{file}: {error}"))),
            }
        };
        let conflict = |before: Option<String>| {
            let now = before.as_deref().map(|t| sha256_hex(t.as_bytes()));
            fail_with(
                "conflict",
                format!("{file} changed since the version the write names"),
                json!({"file": file, "base": now, "text": before}),
            )
        };
        let before = current()?;
        let hash = before.as_deref().map(|t| sha256_hex(t.as_bytes()));
        if hash.as_deref() != base {
            return Err(conflict(before));
        }
        let mut sources = signal_project::read_sources(&self.opening.dir)
            .map_err(|e| fail("does-not-load", e.to_string()))?;
        sources.retain(|s| s.path != file);
        sources.push(signal_project::SourceFile {
            path: file.clone(),
            text: text.to_owned(),
        });
        let does_not_load = |diagnostics: Vec<Diagnostic>| {
            let lines: Vec<String> = located(&self.opening.dir, diagnostics)
                .iter()
                .map(ToString::to_string)
                .collect();
            fail_with(
                "does-not-load",
                format!("not written: {}", lines.join("\n")),
                json!({"file": file, "diagnostics": lines}),
            )
        };
        self.loads_as_edit(Project::from_sources_in(sources, &self.opening.dir))
            .map_err(does_not_load)?;
        // The file as it is now, not as it was read: an edit from elsewhere
        // since then is a conflict, never overwritten. Checked and written
        // under the project's writer lock (ADR 0040).
        let _lock = ctx
            .lock()
            .map_err(|e| fail("write-failed", format!("{file} was not written: {e}")))?;
        let now = current()?;
        if now != before {
            return Err(conflict(now));
        }
        let failed =
            |e: std::io::Error| fail("write-failed", format!("{file} was not written: {e}"));
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(failed)?;
        }
        // Compared once more just before the rename (ADR 0040).
        if !transaction::replace_unchanged(
            &path,
            now.as_deref().map(str::as_bytes),
            text.as_bytes(),
        )
        .map_err(failed)?
        {
            return Err(conflict(current()?));
        }
        // Playing, the watch reloads the file and pushes `graph` once it
        // swaps; stopped, at once.
        if self.run.is_none() {
            self.push_graph(false);
        }
        Ok(json!({
            "type": "file.written",
            "file": file,
            "base": sha256_hex(text.as_bytes()),
            "created": before.is_none(),
        }))
    }

    /// `vendor` (M2.12-1, ADR 0027 §4, operator decision of 2026-10-18): the
    /// library composite `composite` (`lib.<name>`) copied into the project's
    /// `composites/` as `signal vendor` copies it (`as`: the copy's name), by
    /// its all-or-nothing writer, after the host's own checks: `project.toml`
    /// is still the version `base` names (`conflict`), no file it writes is
    /// reached through a link, and the project as it would be left plans as a
    /// reload would (`does-not-load`).
    pub(super) fn vendor(&mut self, message: &Value) -> Result<Value, Failure> {
        // ADR 0051 §10: `slot` instead copies the project a slot links
        // into its own inside (`signal vendor --slot`).
        let slot = message.get("slot").and_then(Value::as_str);
        let composite = match slot {
            Some(_) => "",
            None => message
                .get("composite")
                .and_then(Value::as_str)
                .ok_or_else(|| fail("bad-message", "vendor needs `composite` or `slot`"))?,
        };
        let name = match message.get("as") {
            Some(Value::String(name)) => Some(name.as_str()),
            None | Some(Value::Null) => None,
            Some(_) => return Err(fail("bad-message", "`as` is a string or null")),
        };
        let base = message.get("base").and_then(Value::as_str).ok_or_else(|| {
            fail(
                "bad-message",
                "vendor needs `base`, the SHA-256 of project.toml",
            )
        })?;
        let now = signal_project::read_regular(self.opening.dir.join(PROJECT_FILE))
            .ok()
            .map(|bytes| sha256_hex(&bytes));
        if now.as_deref() != Some(base) {
            return Err(fail_with(
                "conflict",
                format!("{PROJECT_FILE} changed since the version the vendor names"),
                json!({"file": PROJECT_FILE, "base": now}),
            ));
        }
        let library = signal_project::Library::builtin();
        let refused = |error: VendorError| match error {
            VendorError::NotInLibrary(_) => fail("unknown-module", error.to_string()),
            VendorError::InvalidName(_) | VendorError::Exists(_) => {
                fail("bad-value", error.to_string())
            }
            VendorError::Syntax { .. } | VendorError::Invalid(_) => {
                fail("does-not-load", error.to_string())
            }
            VendorError::Changed(ref file) => fail_with(
                "conflict",
                error.to_string(),
                json!({"file": file, "base": signal_project::read_regular(self.opening.dir.join(file)).ok().map(|bytes| sha256_hex(&bytes))}),
            ),
            VendorError::Io { .. } => fail("write-failed", error.to_string()),
        };
        let prepared = match slot {
            Some(slot) => vendor::prepare_slot(&self.opening.dir, slot, library),
            None => vendor::prepare(&self.opening.dir, composite, name, library),
        }
        .map_err(refused)?;
        // What was prepared is the version `base` names (the file may have
        // changed since the check above); `vendor::write` then commits it
        // only while the files are still the ones prepared (ADR 0040).
        let prepared_base = prepared
            .before()
            .iter()
            .find(|f| f.path == PROJECT_FILE)
            .map(|f| sha256_hex(f.text.as_bytes()));
        if prepared_base.as_deref() != Some(base) {
            return Err(fail_with(
                "conflict",
                format!("{PROJECT_FILE} changed since the version the vendor names"),
                json!({"file": PROJECT_FILE, "base": prepared_base}),
            ));
        }
        if let Some(file) = prepared.paths().find(|file| self.linked_file(file)) {
            return Err(fail(
                "write-failed",
                format!(
                    "nothing was vendored: {file} is reached through a link, and only the project's own files are written"
                ),
            ));
        }
        let does_not_load = |diagnostics: Vec<Diagnostic>| {
            let lines: Vec<String> = located(&self.opening.dir, diagnostics)
                .iter()
                .map(ToString::to_string)
                .collect();
            fail_with(
                "does-not-load",
                format!("not vendored: {}", lines.join("\n")),
                json!({"diagnostics": lines}),
            )
        };
        self.loads_as_edit(Project::from_sources_in(
            prepared.after(),
            &self.opening.dir,
        ))
        .map_err(does_not_load)?;
        let vendored = vendor::write(&self.opening.dir, prepared, library).map_err(refused)?;
        if self.run.is_none() {
            self.push_graph(false);
        }
        Ok(json!({
            "type": "vendored",
            "composite": composite,
            "copied": vendored.copied,
            "reused": vendored.reused,
            "rewritten": vendored.rewritten,
        }))
    }
}
