//! What a patch changes beside `project.toml`: panels, the plane, patterns
//! and parts, each written and undone with it.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use signal_project::patch::{self, Op};
use signal_project::session::sink_of;
use signal_project::snapshot::{self as snapshots, SNAPSHOTS_FILE, SnapshotError};
use signal_project::transaction::{self, ProjectLock};
use signal_project::{Diagnostic, Project};

use super::unrestored;
use crate::bindings::{MAIN_PANEL, panel_content};
use crate::host::failure::{Failure, fail, fail_with};
use crate::host::{Host, project_ui};
use crate::panel_write::sha256_hex;

impl Host {
    /// ADR 0037, editable insides: a patch's other file `change` written
    /// (`forward`) or put back, only while it holds the text the other
    /// side names (ADR 0040); `Ok(false)` when it does not.
    pub(super) fn write_side(
        &self,
        change: &patch::FileChange,
        forward: bool,
    ) -> std::io::Result<bool> {
        let path = self.opening.dir.join(&change.path);
        let (expected, target) = if forward {
            (&change.before, &change.after)
        } else {
            (&change.after, &change.before)
        };
        match target {
            Some(text) => {
                if let Some(folder) = path.parent() {
                    fs::create_dir_all(folder)?;
                }
                transaction::replace_unchanged(
                    &path,
                    expected.as_deref().map(str::as_bytes),
                    text.as_bytes(),
                )
            }
            None => {
                if transaction::current(&path)?.as_deref() != expected.as_deref().map(str::as_bytes)
                {
                    return Ok(false);
                }
                match fs::remove_file(&path) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
                    _ => Ok(true),
                }
            }
        }
    }

    /// The patch's other files `done` put back (a later write failed);
    /// what could not be put back, said (empty when all were).
    pub(super) fn undo_sides(&self, done: &[&patch::FileChange]) -> String {
        let results: Vec<(String, std::io::Result<bool>)> = done
            .iter()
            .rev()
            .map(|change| (change.path.clone(), self.write_side(change, false)))
            .collect();
        unrestored(&results)
    }

    /// ADR 0037 §2: the bindings of the project's panels on the slot ports
    /// `renamed` (`slot.old` → `slot.new`) under each instance path of
    /// `paths` (the level's: `""` for the top level) rewritten, each panel compared once more just
    /// before its rename (ADR 0040). Returns the panels written; one not
    /// written is said in `notes` (the level's file holds the rename).
    pub(super) fn rebind(
        &mut self,
        paths: &[String],
        renamed: &[(String, String)],
        notes: &mut Vec<String>,
    ) -> Vec<String> {
        if renamed.is_empty() {
            return Vec::new();
        }
        let renames: Vec<(String, String)> = paths
            .iter()
            .flat_map(|path| {
                renamed
                    .iter()
                    .map(move |(old, new)| (format!("{path}/{old}"), format!("{path}/{new}")))
            })
            .collect();
        let ui = project_ui(&self.opening.dir);
        if fs::symlink_metadata(&ui).is_ok_and(|m| m.file_type().is_symlink()) {
            notes.push(
                "ui/: its bindings were not rewritten (it is reached through a link)".to_owned(),
            );
            return Vec::new();
        }
        let mut written = Vec::new();
        for path in crate::bindings::panel_files(&ui).unwrap_or_default() {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                notes.push(format!(
                    "ui/{name}: its bindings were not rewritten (it is reached through a link)"
                ));
                continue;
            }
            let text = match signal_project::read_regular_to_string(&path) {
                Ok(text) => text,
                Err(error) => {
                    notes.push(format!(
                        "ui/{name}: its bindings were not rewritten ({error})"
                    ));
                    continue;
                }
            };
            let Some(new) = crate::bindings::rewrite_bindings(&text, &renames) else {
                continue;
            };
            match transaction::replace_unchanged(&path, Some(text.as_bytes()), new.as_bytes()) {
                Ok(true) => {
                    // As `panel.write` writes a panel: taken as seen, and every
                    // client gets it.
                    self.seen(&Path::new("ui").join(&name));
                    let html = crate::bindings::panel_content(&new)
                        .ok()
                        .and_then(|(start, end)| new.get(start..end))
                        .map(str::to_owned);
                    if let Some(html) = html {
                        self.broadcast(&json!({
                            "type": "panel.written",
                            "file": name,
                            "base": sha256_hex(new.as_bytes()),
                            "plate": crate::plate::panel_plate(&new),
                            "html": html,
                        }));
                    }
                    written.push(format!("ui/{name}"));
                }
                Ok(false) => notes.push(format!(
                    "ui/{name}: its bindings were not rewritten (another writer changed it meanwhile)"
                )),
                Err(error) => notes.push(format!(
                    "ui/{name}: its bindings were not rewritten ({error})"
                )),
            }
        }
        written
    }

    /// ADR 0046 §7: the parts of the slots whose interface ports `renamed`
    /// (`slot.old` → `slot.new` at `level`) rewritten, `.old` → `.new`, as
    /// the host panels' bindings are ([`Host::rebind`]); the parts written.
    pub(super) fn rebind_parts(
        &mut self,
        level: &str,
        renamed: &[(String, String)],
        notes: &mut Vec<String>,
    ) -> Vec<String> {
        let mut by_part: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for (old, new) in renamed {
            let (Some((slot, from)), Some((_, to))) = (old.split_once('.'), new.split_once('.'))
            else {
                continue;
            };
            by_part
                .entry(signal_project::patch::part_path(level, slot))
                .or_default()
                .push((format!(".{from}"), format!(".{to}")));
        }
        let mut written = Vec::new();
        for (path, renames) in by_part {
            if self.linked_file(&path) {
                if self.opening.dir.join(&path).exists() {
                    notes.push(format!(
                        "{path}: its bindings were not rewritten (it is reached through a link)"
                    ));
                }
                continue;
            }
            let full = self.opening.dir.join(&path);
            let Ok(text) = signal_project::read_regular_to_string(&full) else {
                continue;
            };
            let Some(new) = crate::bindings::rewrite_bindings(&text, &renames) else {
                continue;
            };
            match transaction::replace_unchanged(&full, Some(text.as_bytes()), new.as_bytes()) {
                Ok(true) => {
                    self.seen(Path::new(&path));
                    let html = panel_content(&new)
                        .ok()
                        .and_then(|(start, end)| new.get(start..end))
                        .map(str::to_owned);
                    self.broadcast(&json!({
                        "type": "panel.written",
                        "file": path.trim_start_matches("ui/"),
                        "base": sha256_hex(new.as_bytes()),
                        "plate": crate::plate::panel_plate(&new),
                        "html": html,
                    }));
                    written.push(path);
                }
                Ok(false) => notes.push(format!(
                    "{path}: its bindings were not rewritten (another writer changed it meanwhile)"
                )),
                Err(error) => {
                    notes.push(format!("{path}: its bindings were not rewritten ({error})"))
                }
            }
        }
        written
    }

    /// ADR 0041 with ADR 0037 §2: in `snapshots.toml` (when the project has
    /// one), every snapshot's value (the undo snapshot's too) of a top-level
    /// slot port renamed or removed by the patch follows it, in the order of
    /// `follow` (`slot.old` → `Some(slot.new)`, or removed: `None`), written
    /// under the held `lock` in the file's canonical text; nothing is
    /// written when no value moves. Whether it wrote; a failure is a note
    /// (the level's file holds the edit).
    pub(super) fn resnap(
        &self,
        lock: &ProjectLock,
        follow: &[(String, Option<String>)],
        notes: &mut Vec<String>,
    ) -> bool {
        if follow.is_empty() || !self.opening.dir.join(SNAPSHOTS_FILE).exists() {
            return false;
        }
        let apply = |values: &mut snapshots::Values| {
            let mut moved = false;
            for (old, new) in follow {
                if let Some(value) = values.remove(&format!("/{old}")) {
                    moved = true;
                    if let Some(new) = new {
                        values.insert(format!("/{new}"), value);
                    }
                }
            }
            moved
        };
        let edited = snapshots::edit_locked(
            &self.opening.dir,
            lock,
            |_| Ok(()),
            |all| {
                let mut moved = false;
                for values in all.snapshots.values_mut() {
                    moved |= apply(values);
                }
                if let Some(undo) = &mut all.undo {
                    moved |= apply(undo);
                }
                // Nothing to move: the file is left as it is, byte for byte.
                if moved {
                    Ok(())
                } else {
                    Err(SnapshotError::Changed(String::new()))
                }
            },
        );
        match edited {
            Ok(edited) => edited.wrote,
            Err(SnapshotError::Changed(why)) if why.is_empty() => false,
            Err(error) => {
                notes.push(format!(
                    "{SNAPSHOTS_FILE}: its values were not renamed ({error})"
                ));
                false
            }
        }
    }

    /// Whether `file` (relative to the project) is reached through a link:
    /// the file itself, or for a composite the `composites/` folder. The
    /// project's files are written only in its own folder (`patch`,
    /// `file.write`, `vendor`).
    pub(in crate::host) fn linked_file(&self, file: &str) -> bool {
        let link =
            |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
        link(&self.opening.dir.join(file))
            || (file.starts_with("composites/") && link(&self.opening.dir.join("composites")))
            || (file.starts_with("interfaces/") && link(&self.opening.dir.join("interfaces")))
            || (file.starts_with("ui/") && link(&project_ui(&self.opening.dir)))
            || (file.starts_with("ui/parts/") && link(&self.opening.dir.join("ui/parts")))
            || (file.starts_with("ui/") && !crate::own_file(&self.opening.dir, file))
    }

    /// ADR 0046: a presentation file of the project (`ui/main.html`,
    /// `ui/windows.toml`, `ui/parts/<key>.html`) as it is now; `None` when
    /// it is absent, unreadable or reached through a link (never written).
    pub(in crate::host) fn ui_text(&self, file: &str) -> Option<String> {
        if self.linked_file(file) {
            return None;
        }
        crate::read_own_file(&self.opening.dir, file).ok().flatten()
    }

    /// ADR 0046 §7–8: the panels' side of a patch, added to `patched` as
    /// more of its files with their `panel.restore` inverses (the undo puts
    /// them back first): Group into slot at the top level moves the main
    /// panel's controls on the instance into its new part, the open slot
    /// card in their place, and `ui/windows.toml` and `ui/plane.toml` follow
    /// the moved cards;
    /// an interface edit that removes a port a part binds is `in-use`,
    /// unless `removeControls`, which removes those controls from the part.
    pub(super) fn part_edits(
        &self,
        level: &str,
        ops: &[Op],
        before: &str,
        templates: &BTreeMap<String, signal_project::Interface>,
        patched: &mut patch::Patched,
    ) -> Result<(), Failure> {
        // The presentation files as the patch leaves them: (read, now).
        let mut files: BTreeMap<String, (Option<String>, Option<String>)> = BTreeMap::new();
        let now = |files: &BTreeMap<String, (Option<String>, Option<String>)>,
                   patched: &patch::Patched,
                   path: &str| {
            if let Some((_, now)) = files.get(path) {
                return now.clone();
            }
            match patched.files.iter().find(|c| c.path == path) {
                Some(change) => change.after.clone(),
                None => self.ui_text(path),
            }
        };
        let set = |files: &mut BTreeMap<String, (Option<String>, Option<String>)>,
                   was: Option<String>,
                   path: &str,
                   text: Option<String>| {
            files.entry(path.to_owned()).or_insert((was, None)).1 = text;
        };
        // The slots whose interface an op edits, and those whose part's
        // controls on dropped names go with them (`removeControls`).
        let mut touched: Vec<String> = Vec::new();
        let mut strip: Vec<String> = Vec::new();
        for op in ops {
            match op {
                Op::SlotGroup { .. } | Op::SlotMake { .. } if level.is_empty() => {
                    let instance = match op {
                        Op::SlotGroup { instance, .. } => instance,
                        Op::SlotMake { slot, .. } => slot,
                        _ => continue,
                    };
                    let main = format!("ui/{MAIN_PANEL}");
                    // Without a main panel the default one shows the slot's card.
                    let Some(text) = now(&files, patched, &main) else {
                        continue;
                    };
                    let grouped = panel_content(&text).and_then(|(start, end)| {
                        let content = text.get(start..end).unwrap_or("");
                        match op {
                            Op::SlotMake { slot, .. } => {
                                crate::parts::make_content(content, slot, &patched.made)
                            }
                            Op::SlotGroup { controls, .. } => {
                                crate::parts::group_content(content, instance, controls.as_deref())
                            }
                            _ => Err("no grouping".to_owned()),
                        }
                    });
                    let grouped = match grouped {
                        Ok(grouped) => grouped,
                        Err(why) => {
                            patched.notes.push(format!(
                                "ui/{MAIN_PANEL} was not changed: its controls on {instance} still bind it from the host's panel ({why})"
                            ));
                            continue;
                        }
                    };
                    let Some(new) = crate::parts::with_content(&text, &grouped.host) else {
                        continue;
                    };
                    let renames =
                        crate::plane::plane_renames(&text, &new, &grouped.cards, instance);
                    set(&mut files, Some(text.clone()), &main, Some(new));
                    if let Some(content) = &grouped.part {
                        let path = format!("ui/{}", crate::parts::file_of(instance));
                        if let Some(was) = now(&files, patched, &path) {
                            return Err(fail_with(
                                "bad-value",
                                format!(
                                    "{path} exists already: move or remove it before grouping {instance} (ADR 0046)"
                                ),
                                json!({"file": path, "base": sha256_hex(was.as_bytes())}),
                            ));
                        }
                        set(
                            &mut files,
                            None,
                            &path,
                            Some(crate::parts::part_text(instance, content)),
                        );
                        patched.notes.push(format!(
                            "moved {} control{} on {instance} into {path}",
                            grouped.moved,
                            if grouped.moved == 1 { "" } else { "s" }
                        ));
                    }
                    let windows = crate::WINDOWS_FILE;
                    if let Some(text) = now(&files, patched, windows)
                        && let Some(new) = crate::parts::rename_cards(&text, &grouped.cards, Some(instance))
                    {
                        set(&mut files, Some(text), windows, Some(new));
                    }
                    // ADR 0051 §4: the plane's Stacks follow too, the moved card's entry now the slot's.
                    let plane = format!("ui/{}", crate::plane::PLANE_FILE);
                    if let Some(text) = now(&files, patched, &plane)
                        && let Some(new) = crate::plane::rename_instruments(&text, &renames, instance)
                    {
                        set(&mut files, Some(text), &plane, Some(new));
                    }
                }
                Op::SlotUngroup { slot } if level.is_empty() => {
                    // ADR 0046 §8 (phase 2): the part's controls back into the
                    // main panel in the slot card's place, the part removed.
                    let part_path = format!("ui/{}", crate::parts::file_of(slot));
                    let part = now(&files, patched, &part_path);
                    let part_content = part.as_deref().and_then(|text| {
                        panel_content(text)
                            .ok()
                            .and_then(|(start, end)| text.get(start..end))
                    });
                    let main = format!("ui/{MAIN_PANEL}");
                    if let Some(text) = now(&files, patched, &main) {
                        let ungrouped = panel_content(&text).and_then(|(start, end)| {
                            crate::parts::ungroup_content(
                                text.get(start..end).unwrap_or(""),
                                slot,
                                part_content,
                            )
                        });
                        match ungrouped {
                            Ok((content, renames)) => {
                                if let Some(new) = crate::parts::with_content(&text, &content)
                                    && new != text
                                {
                                    set(&mut files, Some(text.clone()), &main, Some(new));
                                }
                                let windows = crate::WINDOWS_FILE;
                                if let Some(text) = now(&files, patched, windows)
                                    && let Some(new) =
                                        crate::parts::ungroup_cards(&text, &renames, slot)
                                {
                                    set(&mut files, Some(text), windows, Some(new));
                                }
                                let plane = format!("ui/{}", crate::plane::PLANE_FILE);
                                let panel = now(&files, patched, &main).unwrap_or_default();
                                let card = renames
                                    .first()
                                    .and_then(|(_, new)| crate::plane::card_id_of(&panel, new));
                                if let Some(text) = now(&files, patched, &plane)
                                    && let Some(new) =
                                        crate::plane::ungroup_instruments(&text, slot, card.as_deref())
                                {
                                    set(&mut files, Some(text), &plane, Some(new));
                                }
                            }
                            Err(why) => {
                                return Err(fail_with(
                                    "bad-value",
                                    format!(
                                        "{main} is not one the editor writes ({why}): {slot} is not ungrouped"
                                    ),
                                    json!({"file": main}),
                                ));
                            }
                        }
                    } else if part.is_some() {
                        patched.notes.push(format!(
                            "{part_path} removed: without ui/{MAIN_PANEL} the default panel shows {slot}'s parameters"
                        ));
                    }
                    if let Some(part) = part {
                        set(&mut files, Some(part), &part_path, None);
                    }
                }
                Op::SlotUngroup { slot } => patched.notes.push(format!(
                    "{slot} is in the composite {level}: no panel changed"
                )),
                Op::SlotGroup { instance, .. } => patched.notes.push(format!(
                    "{instance} is in the composite {level}: no control moved (a part here would be every instance's; add one with Edit layout)"
                )),
                Op::SlotInterface {
                    slot,
                    rename,
                    remove_controls,
                    ..
                } => {
                    if *remove_controls {
                        strip.push(slot.clone());
                    }
                    touched.push(slot.clone());
                    // A rename onto a name the part binds already would
                    // merge two binds, and its undo could not part them.
                    let path = signal_project::patch::part_path(level, slot);
                    if let Some(text) = now(&files, patched, &path) {
                        for new in rename.values() {
                            let on = crate::parts::controls_on(&text, std::slice::from_ref(new));
                            if !on.is_empty() {
                                return Err(fail(
                                    "bad-value",
                                    format!(
                                        "not renamed: {path} binds .{new} already ({}); rename or remove those controls first",
                                        on.join(", ")
                                    ),
                                ));
                            }
                        }
                    }
                }
                Op::SlotRestore { slot, .. } => touched.push(slot.clone()),
                _ => {}
            }
        }
        // Every interface edit that drops a name the part binds (a remove,
        // a template set or detached, an undo's restore): `in-use`, unless
        // its controls go too. A renamed name is not dropped: its binds follow.
        touched.sort();
        touched.dedup();
        for slot in &touched {
            let path = signal_project::patch::part_path(level, slot);
            let Some(text) = now(&files, patched, &path) else {
                continue;
            };
            let Some(was) = signal_project::patch::interface_names(before, slot, templates) else {
                continue;
            };
            let is = signal_project::patch::interface_names(&patched.text, slot, templates)
                .unwrap_or_default();
            let renamed: Vec<&str> = patched
                .renamed
                .iter()
                .filter_map(|(old, _)| old.strip_prefix(&format!("{slot}.")))
                .collect();
            let dropped: Vec<String> = was
                .into_iter()
                .filter(|n| !is.contains(n) && !renamed.contains(&n.as_str()))
                .collect();
            let on = crate::parts::controls_on(&text, &dropped);
            if on.is_empty() {
                continue;
            }
            if !strip.contains(slot) {
                let references: Vec<Value> = on
                    .iter()
                    .map(|c| json!({"file": path, "text": c}))
                    .collect();
                return Err(fail_with(
                    "in-use",
                    format!(
                        "not removed: {path} binds it ({}); remove its controls too with removeControls",
                        on.join(", ")
                    ),
                    json!({"references": references}),
                ));
            }
            match crate::parts::without_controls(&text, &dropped) {
                Ok(Some(new)) => {
                    set(&mut files, Some(text), &path, Some(new));
                    patched
                        .notes
                        .push(format!("removed {} from {path}", on.join(", ")));
                }
                Ok(None) => {}
                Err(why) => {
                    return Err(fail(
                        "bad-value",
                        format!(
                            "{path}'s controls were not removed: it is not a panel the editor writes ({why}); edit it by hand"
                        ),
                    ));
                }
            }
        }
        let mut undo = Vec::new();
        for (path, (before, after)) in files {
            if before == after {
                continue;
            }
            if patched.files.iter().any(|c| c.path == path) {
                return Err(fail(
                    "bad-value",
                    format!(
                        "{path}: a patch writes it once (a panel.restore and a slot op of the same patch)"
                    ),
                ));
            }
            undo.push(Op::PanelRestore {
                file: path.trim_start_matches("ui/").to_owned(),
                text: before.clone(),
                was: after.clone(),
            });
            patched.files.push(patch::FileChange {
                path,
                before,
                after,
            });
        }
        if !undo.is_empty() {
            undo.append(&mut patched.inverse);
            patched.inverse = undo;
        }
        Ok(())
    }

    /// ADR 0046 §8: an untrusted `panel.restore` (an inverse a client sends
    /// back). A text a patch of this host wrote or replaced (its SHA-256 in
    /// `restorable`) is taken whole: the undo and redo of what the host
    /// did, a hand-written part removed with its slot included. Any other
    /// text holds only what the panel editor writes: an HTML file's
    /// `<signal-panel>` content in its canonical form (the whitelist, no
    /// comment) and, outside that element, what the file holds now; a part
    /// that does not exist exactly as a new part is written
    /// ([`crate::parts::part_text`]). `ui/windows.toml` and `ui/plane.toml`
    /// must read as TOML.
    pub(super) fn panel_restore_allowed(&self, file: &str, text: &str) -> Result<(), Failure> {
        let refused = |why: String| fail("bad-value", format!("panel.restore of ui/{file}: {why}"));
        // What this host itself wrote or replaced (an undo, a redo): whole.
        if self
            .opening
            .restorable
            .contains(&sha256_hex(text.as_bytes()))
        {
            return Ok(());
        }
        if file == "windows.toml" || file == crate::plane::PLANE_FILE {
            return text
                .parse::<toml_edit::DocumentMut>()
                .map(|_| ())
                .map_err(|e| refused(format!("not TOML ({})", e.to_string().trim())));
        }
        let (start, end) = panel_content(text).map_err(refused)?;
        let content = text.get(start..end).unwrap_or("");
        let tree = crate::parts::parse(content)
            .map_err(|why| refused(format!("its panel is not one the editor reads ({why})")))?;
        // The canonical text only: no comment can hide anything.
        if crate::parts::serialize(&tree) != content {
            return Err(refused(
                "its panel is not in the form the editor writes (canonical, no comment)".to_owned(),
            ));
        }
        let outside = |t: &str, s: usize, e: usize| {
            format!("{}{}", t.get(..s).unwrap_or(""), t.get(e..).unwrap_or(""))
        };
        match self.ui_text(&format!("ui/{file}")) {
            Some(now) => {
                let (s, e) = panel_content(&now).map_err(refused)?;
                if outside(&now, s, e) != outside(text, start, end) {
                    return Err(refused(
                        "it changes the file outside its <signal-panel>".to_owned(),
                    ));
                }
            }
            None => {
                // A new part exactly as one is written: its comment and its
                // `<signal-panel part>`, nothing else.
                let key = crate::parts::key_of(file)
                    .ok_or_else(|| refused("only a slot's part is made by a restore".to_owned()))?;
                if crate::parts::part_text(key, content) != text {
                    return Err(refused(
                        "a new part is written as the editor writes one: its comment and its <signal-panel part> alone"
                            .to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }

    /// The edited project `new` (its files as an edit would leave them),
    /// planned as a reload would: it must have its audio sink and, while
    /// playing, the running project must be able to take it. Every edit of
    /// the project's text checks this before it writes (`patch`,
    /// `pattern.write`, `file.write`, `vendor`).
    pub(in crate::host) fn loads_as_edit(
        &self,
        new: Result<Project, Vec<Diagnostic>>,
    ) -> Result<(), Vec<Diagnostic>> {
        let new = new?;
        let planned = new.plan(&self.registry)?.plan;
        sink_of(&new, &planned)?;
        if let Some(run) = &self.run {
            // `self.plan` is the running project's plan, kept with it.
            signal_project::live::check_edit(
                &run.current,
                self.plan.as_ref(),
                &new,
                planned,
                &self.registry,
            )?;
        }
        Ok(())
    }
}
