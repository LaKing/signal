//! Pattern files read and written.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use signal_project::{Diagnostic, PATTERNS, Project, located, transaction};

use crate::host::Host;
use crate::host::failure::{Failure, fail, fail_with};
use crate::host::writer::WriteCtx;
use crate::panel_write::sha256_hex;

impl Host {
    /// The pattern file of `pattern.read` and `pattern.write` (ADR 0028 §7):
    /// `patterns/<name>.toml` of the project served, from a name (never a
    /// path), and whether it is reached through a link (a linked `patterns/`
    /// or file, never read or written).
    pub(in crate::host) fn pattern_path(
        &self,
        message: &Value,
    ) -> Result<(String, PathBuf, bool), Failure> {
        if self.app.as_ref().is_some_and(|m| !m.opened) {
            return Err(fail("no-project", "open a project folder first"));
        }
        let name = message
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("bad-message", "a pattern message needs `name`"))?;
        // ADR 0035 §10: `include/<key>/<name>`, a pattern of the project
        // the top-level instance `key` includes, read from its folder.
        if let Some(rest) = name.strip_prefix("include/") {
            let unknown = || fail("unknown-pattern", format!("no included pattern '{name}'"));
            let (key, pattern) = rest.split_once('/').ok_or_else(unknown)?;
            let mut chars = pattern.chars();
            let valid = chars.next().is_some_and(|c| c.is_ascii_lowercase())
                && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
            let ui = crate::http::include_ui(&self.opening.dir, key).filter(|_| valid);
            let project = ui.as_deref().and_then(Path::parent).ok_or_else(unknown)?;
            let folder = project.join(PATTERNS);
            let path = folder.join(format!("{pattern}.toml"));
            let link =
                |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
            let linked = link(&folder) || link(&path);
            return Ok((name.to_owned(), path, linked));
        }
        let mut chars = name.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_lowercase())
            && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !valid {
            return Err(fail(
                "bad-value",
                format!(
                    "`{name}` is not a pattern name: a-z, 0-9 and _, starting with a-z (the file is patterns/<name>.toml)"
                ),
            ));
        }
        let folder = self.opening.dir.join(PATTERNS);
        let path = folder.join(format!("{name}.toml"));
        let link =
            |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
        let linked = link(&folder) || link(&path);
        Ok((name.to_owned(), path, linked))
    }

    /// `pattern.read` (ADR 0028 §7): a pattern file's text, its SHA-256 (the
    /// `base` a `pattern.write` names) and its kind (`null` for a file that
    /// does not read as a pattern). A missing file reads as `exists: false`.
    pub(in crate::host) fn pattern_read(&self, message: &Value) -> Result<Value, Failure> {
        let (name, path, linked) = self.pattern_path(message)?;
        if linked {
            return Err(fail(
                "unknown-pattern",
                format!(
                    "{PATTERNS}/{name}.toml is reached through a link: patterns are read and written only in the project's own {PATTERNS}/"
                ),
            ));
        }
        let text = match signal_project::read_regular_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(
                    json!({"type": "pattern.read", "name": name, "exists": false,
                    "base": null, "text": null, "kind": null}),
                );
            }
            Err(error) => {
                return Err(fail(
                    "unknown-pattern",
                    format!("{PATTERNS}/{name}.toml: {error}"),
                ));
            }
        };
        Ok(json!({
            "type": "pattern.read",
            "name": name,
            "exists": true,
            "base": sha256_hex(text.as_bytes()),
            "kind": signal_project::pattern_kind(&text),
            "text": text,
        }))
    }

    /// `pattern.write` (ADR 0028 §7, as `patch` and `panel.write`): `text`
    /// becomes `patterns/<name>.toml` when the file is still the version
    /// `base` names (`null`: it does not exist yet; `conflict` otherwise,
    /// with its text) and the project, with it, loads and plans as a reload
    /// would (`does-not-load` names every problem); written atomically,
    /// never through a link, and not taken as seen, so the watch applies it
    /// live (a swap at an edit frame). Nothing is written when a step
    /// refuses.
    pub(in crate::host) fn pattern_write(
        &mut self,
        ctx: &WriteCtx,
        message: &Value,
    ) -> Result<Value, Failure> {
        let (name, path, linked) = self.pattern_path(message)?;
        if name.starts_with("include/") {
            return Err(fail(
                "not-editable",
                format!("{name} is a linked project's pattern: open that project to edit it"),
            ));
        }
        let file = format!("{PATTERNS}/{name}.toml");
        let text = message
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("bad-message", "pattern.write needs `text`"))?;
        let base = match message.get("base") {
            Some(Value::String(base)) => Some(base.as_str()),
            None | Some(Value::Null) => None,
            Some(_) => return Err(fail("bad-message", "`base` is a string or null")),
        };
        if linked {
            return Err(fail(
                "write-failed",
                format!(
                    "{file} was not written: it is reached through a link, and patterns are written only in the project's own {PATTERNS}/"
                ),
            ));
        }
        let current = |path: &Path| -> Result<Option<String>, Failure> {
            match signal_project::read_regular_to_string(path) {
                Ok(text) => Ok(Some(text)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(fail("write-failed", format!("{file}: {error}"))),
            }
        };
        let conflict = |before: Option<String>| {
            let now = before.as_deref().map(|t| sha256_hex(t.as_bytes()));
            fail_with(
                "conflict",
                format!("{file} changed since the version the editor started from"),
                json!({"name": name, "file": file, "base": now, "text": before}),
            )
        };
        let before = current(&path)?;
        if before
            .as_deref()
            .map(|t| sha256_hex(t.as_bytes()))
            .as_deref()
            != base
        {
            return Err(conflict(before));
        }
        // The project with the new text, loaded and compiled as a reload
        // would: the pattern's own errors and those of the instances naming it.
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
                json!({"name": name, "file": file, "diagnostics": lines}),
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
        let now = current(&path)?;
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
            return Err(conflict(current(&path)?));
        }
        // Playing, the watch reloads the file and swaps it in.
        Ok(json!({
            "type": "pattern.written",
            "name": name,
            "file": file,
            "base": sha256_hex(text.as_bytes()),
            "created": before.is_none(),
        }))
    }
}
