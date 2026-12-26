//! Panels checked, read and written.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use signal_project::transaction;

use crate::bindings::{MAIN_PANEL, Targets, check_file, panel_content};
use crate::host::failure::{Failure, fail, fail_with};
use crate::host::writer::WriteCtx;
use crate::host::{Host, project_ui, with};
use crate::panel_write::{check_content, first_file, replace, sha256_hex};

impl Host {
    /// `panel.check`: the binding check of a panel file in the project's
    /// `ui/` against the running plan, as `signal ui check` makes it.
    pub(in crate::host) fn panel_check(&self, message: &Value) -> Result<Value, Failure> {
        let name = message.get("file").and_then(Value::as_str).unwrap_or("");
        let unknown = || {
            fail(
                "unknown-panel",
                format!("no panel '{name}' in the project's ui/ folder"),
            )
        };
        if !name.ends_with(".html") {
            return Err(unknown());
        }
        // ADR 0035 §10: an included panel, checked rooted at its include.
        let include = name
            .strip_prefix("include/")
            .and_then(|rest| rest.split_once('/'));
        let path = match include {
            Some((key, file)) => crate::http::include_ui(&self.opening.dir, key)
                .and_then(|folder| crate::http::file(&folder, file)),
            None => crate::http::file(&project_ui(&self.opening.dir), name),
        }
        .ok_or_else(unknown)?;
        let text = signal_project::read_regular_to_string(path).map_err(|_| unknown())?;
        let plan = self
            .plan
            .as_ref()
            .ok_or_else(|| fail("not-playing", "the project has no plan"))?;
        let targets = Targets {
            plan,
            panel: &self.panel,
        };
        // ADR 0046: a slot's part is checked at its roots.
        let checked = match include {
            Some((key, _)) => crate::bindings::check_include(name, key, &text, &targets),
            None => check_file(name, &text, &targets),
        };
        let diagnostics: Vec<Value> = checked
            .findings
            .iter()
            .map(|f| {
                let value = serde_json::to_value(&f.diagnostic).unwrap_or(Value::Null);
                with(value, "control", json!(f.control))
            })
            .collect();
        Ok(json!({
            "type": "panel.check",
            "file": checked.file,
            "controls": checked.controls,
            "bindings": checked.bindings,
            "ok": !checked.failed(),
            "diagnostics": diagnostics,
        }))
    }

    /// The panel file `name` of `panel.read` and `panel.write`: an `.html`
    /// file in the project's `ui/` by the static files' rules
    /// ([`crate::http::file`]: no `..`, no hidden segment, no escape through
    /// a link), or `ui/main.html` when it does not exist yet (the generated
    /// default panel's first write). Never outside the project served.
    fn panel_path(&self, name: &str) -> Result<(PathBuf, bool), Failure> {
        let unknown = || {
            fail(
                "unknown-panel",
                format!("no panel '{name}' in the project's ui/ folder"),
            )
        };
        if !name.ends_with(".html") {
            return Err(unknown());
        }
        let ui = project_ui(&self.opening.dir);
        // Written only where it resolves inside the project served, never
        // through a link (a linked `ui/` or file is served, not edited).
        let link =
            |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
        let part = crate::parts::key_of(name);
        if link(&ui)
            || link(&ui.join(name))
            || (part.is_some() && link(&ui.join(crate::parts::PARTS_DIR)))
            || (crate::parts::template_of(name).is_some()
                && link(&ui.join(crate::parts::TEMPLATES_DIR)))
        {
            return Err(fail(
                "unknown-panel",
                format!(
                    "ui/{name} is reached through a link: the editor writes only the project's own files"
                ),
            ));
        }
        if let Some(path) = crate::http::file(&ui, name) {
            let project = fs::canonicalize(&self.opening.dir).map_err(|_| unknown())?;
            return if path.starts_with(&project) {
                Ok((path, true))
            } else {
                Err(unknown())
            };
        }
        // ADR 0046 §5: a slot's part, made by its first write.
        if let Some(key) = part
            && self.panel.part_roots(key).is_some()
            && fs::symlink_metadata(ui.join(name)).is_err()
        {
            return Ok((ui.join(name), false));
        }
        // ADR 0046 §9: a project template's part, made by its first write,
        // once a slot starts from the template.
        if let Some(template) = crate::parts::template_of(name)
            && !self.panel.template_slots(template).is_empty()
            && fs::symlink_metadata(ui.join(name)).is_err()
        {
            return Ok((ui.join(name), false));
        }
        let main = ui.join(MAIN_PANEL);
        if name == MAIN_PANEL && fs::symlink_metadata(&main).is_err() {
            return Ok((main, false));
        }
        Err(unknown())
    }

    /// `panel.read` (ADR 0026 §5): a panel file's text and its SHA-256 (the
    /// `base` a `panel.write` names), the content of its `<signal-panel>`
    /// (or why it has no one to edit), and whether a write can be checked
    /// (`planned`: the project has a plan). A missing `ui/main.html` reads
    /// as `exists: false` with `base: null`: the generated panel.
    pub(in crate::host) fn panel_read(&self, message: &Value) -> Result<Value, Failure> {
        let name = message.get("file").and_then(Value::as_str).unwrap_or("");
        // ADR 0035 §10: an include's panel, read-only here.
        if let Some(rest) = name.strip_prefix("include/") {
            return self.include_panel_read(name, rest);
        }
        let (path, exists) = self.panel_path(name)?;
        let planned = self.plan.is_some();
        if !exists {
            return Ok(
                json!({"type": "panel.read", "file": name, "exists": false, "base": null,
                "plate": null, "text": null, "html": null, "editable": true, "reason": null, "planned": planned}),
            );
        }
        let text = signal_project::read_regular_to_string(&path)
            .map_err(|e| fail("unknown-panel", format!("ui/{name}: {e}")))?;
        let (html, reason) = match panel_content(&text) {
            Ok((start, end)) => (json!(text[start..end]), Value::Null),
            Err(reason) => (Value::Null, json!(reason)),
        };
        Ok(json!({
            "type": "panel.read",
            "file": name,
            "exists": true,
            "base": sha256_hex(text.as_bytes()),
            "plate": crate::plate::panel_plate(&text),
            "text": text,
            "html": html,
            "editable": reason.is_null(),
            "reason": reason,
            "planned": planned,
        }))
    }

    /// ADR 0035 §10: `panel.read` of `include/<key>/<file>.html`, the panel
    /// of the project the top-level instance `key` includes (or its slot
    /// loads), from that project's `ui/` by the static files' rules: never
    /// editable here ("linked project: open <name> to edit it").
    fn include_panel_read(&self, name: &str, rest: &str) -> Result<Value, Failure> {
        let unknown = || fail("unknown-panel", format!("no included panel '{name}'"));
        let (key, file) = rest.split_once('/').ok_or_else(unknown)?;
        if !file.ends_with(".html") {
            return Err(unknown());
        }
        let folder = crate::http::include_ui(&self.opening.dir, key).ok_or_else(unknown)?;
        let linked = fs::symlink_metadata(&folder).is_ok_and(|m| m.file_type().is_symlink());
        let path = (!linked)
            .then(|| crate::http::file(&folder, file))
            .flatten()
            .ok_or_else(unknown)?;
        let text = signal_project::read_regular_to_string(&path)
            .map_err(|e| fail("unknown-panel", format!("{name}: {e}")))?;
        let html = panel_content(&text).map_or(Value::Null, |(start, end)| json!(text[start..end]));
        let project = folder
            .parent()
            .and_then(|p| p.file_name())
            .map_or_else(|| key.to_owned(), |n| n.to_string_lossy().into_owned());
        Ok(json!({
            "type": "panel.read",
            "file": name,
            "exists": true,
            "base": sha256_hex(text.as_bytes()),
            "plate": crate::plate::panel_plate(&text),
            "text": text,
            "html": html,
            "editable": false,
            "reason": format!("linked project: open {project} to edit it"),
            "planned": self.plan.is_some(),
        }))
    }

    /// `panel.write` (ADR 0026 §5): replaces the content of the file's one
    /// `<signal-panel>` with `html`, keeping every byte outside it, after
    /// checking `html` against the whitelist again, that the file is still
    /// the version `base` names (`conflict` otherwise, with its text), and
    /// the bindings as `panel.check` does; written atomically as `commit`
    /// writes, and taken as seen by the watch. A missing `ui/main.html`
    /// (`base: null`) is created with the standard head.
    pub(in crate::host) fn panel_write(
        &mut self,
        ctx: &WriteCtx,
        message: &Value,
    ) -> Result<Value, Failure> {
        let name = message.get("file").and_then(Value::as_str).unwrap_or("");
        let html = message
            .get("html")
            .and_then(Value::as_str)
            .ok_or_else(|| fail("bad-message", "panel.write needs `html`"))?;
        let base = match message.get("base") {
            Some(Value::String(base)) => Some(base.as_str()),
            None | Some(Value::Null) => None,
            Some(_) => return Err(fail("bad-message", "`base` is a string or null")),
        };
        // ADR 0047 §2: the plate on <signal-panel> itself, outside its
        // content: a string sets it, null removes it, no field keeps it.
        let plate = match message.get("plate") {
            None => None,
            Some(Value::Null) => Some(None),
            Some(Value::String(plate)) => Some(Some(plate.as_str())),
            Some(_) => return Err(fail("bad-message", "`plate` is a string or null")),
        };
        if let Some(Some(value)) = plate
            && crate::plate::parse_plate(value).is_none()
        {
            return Err(fail(
                "bad-html",
                format!(
                    "not written: plate=\"{value}\" is not two whole numbers of plate units (1 to {})",
                    crate::plate::MAX_PLATE
                ),
            ));
        }
        let (path, _) = self.panel_path(name)?;
        check_content(html).map_err(|why| fail("bad-html", format!("not written: {why}")))?;
        // The version check and the write under the project's writer lock
        // (ADR 0040), on the file as it is now.
        let _lock = ctx
            .lock()
            .map_err(|e| fail("write-failed", format!("ui/{name} was not written: {e}")))?;
        let before = match signal_project::read_regular_to_string(&path) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(fail("write-failed", format!("ui/{name}: {e}"))),
        };
        let exists = before.is_some();
        let conflict = |before: Option<&str>| {
            let current = before.map(|t| sha256_hex(t.as_bytes()));
            let html = before.and_then(|t| panel_content(t).ok().map(|(s, e)| t[s..e].to_owned()));
            let plate = before.and_then(crate::plate::panel_plate);
            fail_with(
                "conflict",
                format!("ui/{name} changed since the version the editor started from"),
                json!({"file": name, "base": current, "text": before, "html": html, "plate": plate}),
            )
        };
        let current = before.as_deref().map(|t| sha256_hex(t.as_bytes()));
        if current.as_deref() != base {
            return Err(conflict(before.as_deref()));
        }
        let after = match &before {
            Some(text) => {
                let range = panel_content(text).map_err(|why| fail("not-editable", why))?;
                replace(text, range, html)
            }
            // ADR 0046 §5: a slot's part, made by its first write.
            None => match (crate::parts::key_of(name), crate::parts::template_of(name)) {
                (Some(key), _) => crate::parts::part_text(key, html),
                (None, Some(template)) => crate::parts::template_part_text(template, html),
                (None, None) => first_file(&self.project_name(), html),
            },
        };
        let after = match plate {
            Some(plate) => crate::plate::with_plate(&after, plate)
                .map_err(|why| fail("not-editable", format!("not written: {why}")))?,
            None => after,
        };
        let plan = self.plan.as_ref().ok_or_else(|| {
            fail(
                "not-playing",
                "the project has no plan: the bindings cannot be checked",
            )
        })?;
        let targets = Targets {
            plan,
            panel: &self.panel,
        };
        let checked = check_file(name, &after, &targets);
        if checked.failed() {
            let diagnostics: Vec<Value> = checked
                .findings
                .iter()
                .map(|f| {
                    let value = serde_json::to_value(&f.diagnostic).unwrap_or(Value::Null);
                    with(value, "control", json!(f.control))
                })
                .collect();
            let first = checked
                .findings
                .iter()
                .find(|f| f.diagnostic.severity == signal_project::Severity::Error)
                .map(|f| f.diagnostic.message.clone())
                .unwrap_or_default();
            return Err(fail_with(
                "bad-binding",
                format!("not written: {first}"),
                json!({"file": name, "diagnostics": diagnostics}),
            ));
        }
        let failed =
            |e: std::io::Error| fail("write-failed", format!("ui/{name} was not written: {e}"));
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(failed)?;
        }
        // Compared once more just before the rename (ADR 0040).
        if !transaction::replace_unchanged(
            &path,
            before.as_deref().map(str::as_bytes),
            after.as_bytes(),
        )
        .map_err(failed)?
        {
            let now = signal_project::read_regular_to_string(&path).ok();
            return Err(conflict(now.as_deref()));
        }
        self.seen(&Path::new("ui").join(name));
        Ok(json!({
            "type": "panel.written",
            "file": name,
            "base": sha256_hex(after.as_bytes()),
            "plate": crate::plate::panel_plate(&after),
            "created": !exists,
        }))
    }
}
