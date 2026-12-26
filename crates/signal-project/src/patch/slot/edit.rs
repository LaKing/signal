//! The slot operations: what each writes, and its way back.

use std::collections::BTreeMap;

use toml_edit::{DocumentMut, Item as TomlItem};

use super::read::{
    Read, interface_port, is_slot, json_text, name_problem, port_text, read_slot, voices_text,
};
use super::table::{apply_change, entry, without_entry};
use super::write::{exported, interface_text, key_index, prune, rewrite};
use super::{Change, PortJson, role_key, writable};
use crate::patch::{PatchError, Patching, Scheme, bad, map, refused};
use crate::slot::{InterfacePort, Role};

/// What a slot op asks for, once read.
pub(in crate::patch) enum SlotEdit<'o> {
    Load {
        load: &'o str,
        map: Option<&'o BTreeMap<String, serde_json::Value>>,
        set: Option<&'o BTreeMap<String, f64>>,
    },
    Unload,
    Map(&'o BTreeMap<String, serde_json::Value>),
    /// ADR 0044 §7: `voices` written (`null` removes it).
    Voices(&'o serde_json::Value),
    Interface {
        add: &'o [PortJson],
        remove: &'o [String],
        rename: &'o BTreeMap<String, String>,
        retype: &'o [PortJson],
        remove_wires: bool,
        detach: bool,
        template: Option<&'o str>,
    },
}

/// What a slot op did: the inverse changes (in the order to apply them),
/// the connection ops it ran (their inverses), the wires it renamed and the
/// notes for the reply.
pub(in crate::patch) struct SlotDone {
    pub(in crate::patch) changes: Vec<Change>,
    pub(in crate::patch) wires: BTreeMap<String, String>,
    pub(in crate::patch) before: Vec<crate::patch::Op>,
}

impl Patching<'_> {
    pub(in crate::patch) fn ensure_slot(&self, slot: &str) -> Result<(), PatchError> {
        let m = map(&self.text, &Scheme::LEVEL).map_err(|e| refused("does-not-load", e))?;
        if !m.entries.iter().any(|e| e.name == slot) {
            return Err(refused(
                "unknown-instance",
                format!("no instance `{slot}` at this level"),
            ));
        }
        if !is_slot(&self.text, slot) {
            return Err(bad(format!(
                "`{slot}` is not a slot (it has no `slot` key)"
            )));
        }
        Ok(())
    }

    /// Applies `changes` to slot `slot`'s entry, and renames the wires
    /// `wires` (`port` → `new port`) at the level; returns the inverse
    /// changes, last first.
    pub(in crate::patch) fn restore(
        &mut self,
        slot: &str,
        changes: &[Change],
        wires: &BTreeMap<String, String>,
    ) -> Result<(Vec<Change>, BTreeMap<String, String>), PatchError> {
        // ADR 0046 §8: `slot.group`'s undo (and its redo) writes `module`
        // or `project`, the key the slot replaced: the entry is a slot on
        // one side, an instance of what it held on the other.
        let grouping = changes
            .iter()
            .any(|c| c.path.len() == 1 && matches!(c.path[0].as_str(), "module" | "project"));
        let was_slot = is_slot(&self.text, slot);
        if grouping {
            let m = map(&self.text, &Scheme::LEVEL).map_err(|e| refused("does-not-load", e))?;
            if !m.entries.iter().any(|e| e.name == slot) {
                return Err(refused(
                    "unknown-instance",
                    format!("no instance `{slot}` at this level"),
                ));
            }
        } else {
            self.ensure_slot(slot)?;
        }
        for change in changes {
            let ungroup = grouping
                && change.path.len() == 1
                && matches!(change.path[0].as_str(), "module" | "project");
            if change.path.is_empty() || !(ungroup || writable(&change.path[0])) {
                return Err(bad(format!(
                    "a slot op writes only the slot's own keys, not `{}`",
                    change.path.join(".")
                )));
            }
        }
        for (old, new) in wires {
            for name in [old, new] {
                if let Some(problem) = name_problem(name) {
                    return Err(bad(problem));
                }
            }
        }
        let mut doc: DocumentMut = self
            .text
            .parse()
            .map_err(|_| refused("does-not-load", "the file does not parse"))?;
        // What the edit may change outside the slot's entry: the wires and
        // exports it renames, and nothing else (checked at the end).
        let mut outside = doc.clone();
        for (old, new) in wires {
            let (from, to) = (format!("{slot}.{old}"), format!("{slot}.{new}"));
            for key in ["wiring", "exports"] {
                if let Some(item) = outside.get_mut(key) {
                    rewrite(item, &from, &to);
                }
            }
        }
        let outside = without_entry(outside, slot);
        let mut inverse = Vec::new();
        // A template name (`slot = "lib.voice"`) edited inside becomes its
        // table form first, so the undo gives the name back.
        let named = entry(&mut doc, slot)
            .and_then(|t| t.get("slot").and_then(TomlItem::as_str).map(str::to_owned));
        // Not when the changes write `slot` whole before any key in it (a
        // redo, which sets the table form itself, its precondition the name).
        if let Some(from) = named
            && changes
                .iter()
                .find(|c| c.path.first().is_some_and(|k| k == "slot"))
                .is_some_and(|c| c.path.len() > 1)
        {
            let text = format!("{{ from = {} }}", json_text(&serde_json::json!(from))?);
            let change = Change {
                path: vec!["slot".to_owned()],
                value: Some(text),
                at: None,
                decor: None,
                was: None,
            };
            inverse.extend(apply_change(&mut doc, slot, &change)?);
        }
        for change in changes {
            inverse.extend(apply_change(&mut doc, slot, change)?);
        }
        // A role table, `map` or `set` left empty goes, but `slot = {}` stays.
        for key in ["map", "set"] {
            prune(&mut doc, slot, &[key], &mut inverse);
        }
        for role in ["inputs", "outputs", "parameters"] {
            prune(&mut doc, slot, &["slot", role], &mut inverse);
        }
        prune(&mut doc, slot, &["slot", "remove"], &mut inverse);
        let mut back = BTreeMap::new();
        for (old, new) in wires {
            let (from, to) = (format!("{slot}.{old}"), format!("{slot}.{new}"));
            for key in ["wiring", "exports"] {
                if let Some(item) = doc.get_mut(key) {
                    rewrite(item, &from, &to);
                }
            }
            back.insert(new.clone(), old.clone());
            self.renamed.push((from.clone(), to.clone()));
            self.follow.push((from, Some(to)));
        }
        inverse.reverse();
        let text = doc.to_string();
        let after: DocumentMut = text
            .parse()
            .map_err(|_| bad("the slot op leaves a file that does not parse"))?;
        if without_entry(after, slot) != outside {
            return Err(bad(
                "a slot op writes only the slot's own entry and the wires on its ports",
            ));
        }
        if grouping {
            // A slot on one side, an instance of its content (one `module`
            // or `project`, and no slot key) on the other.
            let now_slot = is_slot(&text, slot);
            let plain = |text: &str| {
                let Ok(mut doc) = text.parse::<DocumentMut>() else {
                    return false;
                };
                entry(&mut doc, slot).is_some_and(|t| {
                    let module = t.get("module").and_then(TomlItem::as_str).is_some();
                    let project = t.get("project").and_then(TomlItem::as_str).is_some();
                    t.get("slot").is_none()
                        && t.get("load").is_none()
                        && t.get("map").is_none()
                        && module != project
                })
            };
            let fits = match (was_slot, now_slot) {
                (true, false) => plain(&text),
                (false, true) => plain(&self.text),
                _ => false,
            };
            if !fits {
                return Err(bad(
                    "a slot.restore that writes `module` or `project` makes a slot the instance it held, or back",
                ));
            }
            map(&text, &Scheme::LEVEL).map_err(|e| refused("does-not-load", e))?;
            self.text = text;
            return Ok((inverse, back));
        }
        self.text = text;
        // The slot is still a slot, and the file still parses as a level.
        self.ensure_slot(slot)?;
        Ok((inverse, back))
    }

    /// The changes a slot op makes, applied; its inverse ops, in the order
    /// of the forward steps (the patch reverses the whole list).
    pub(in crate::patch) fn slot_edit(
        &mut self,
        slot: &str,
        edit: SlotEdit<'_>,
    ) -> Result<Vec<crate::patch::Op>, PatchError> {
        self.ensure_slot(slot)?;
        let read = read_slot(&self.text, slot, self.ctx.templates)?;
        let done = self.plan_edit(slot, &read, edit)?;
        let mut inverses = done.before;
        let (changes, wires) = self.restore(slot, &done.changes, &done.wires)?;
        inverses.push(crate::patch::Op::SlotRestore {
            slot: slot.to_owned(),
            changes,
            wires,
        });
        Ok(inverses)
    }

    fn plan_edit(
        &mut self,
        slot: &str,
        read: &Read,
        edit: SlotEdit<'_>,
    ) -> Result<SlotDone, PatchError> {
        let mut changes = Vec::new();
        let mut wires = BTreeMap::new();
        let mut before = Vec::new();
        let set = |path: &[&str], value: Option<String>| Change {
            path: path.iter().map(|s| (*s).to_owned()).collect(),
            value,
            at: None,
            decor: None,
            was: None,
        };
        match edit {
            SlotEdit::Load {
                load,
                map,
                set: values,
            } => {
                let load = load.trim();
                if load.is_empty() || load.len() > 1024 || load.chars().any(char::is_control) {
                    return Err(bad(
                        "`load` is a module reference or a project path, 1 to 1024 characters",
                    ));
                }
                changes.push(set(&["load"], Some(json_text(&serde_json::json!(load))?)));
                let content = (self.ctx.content)(load);
                match map {
                    Some(map) => {
                        for (key, value) in map {
                            if !matches!(
                                value,
                                serde_json::Value::String(_) | serde_json::Value::Bool(false)
                            ) {
                                return Err(bad(format!("`map.{key}`: a content name or false")));
                            }
                        }
                        let text = (!map.is_empty())
                            .then(|| json_text(&serde_json::to_value(map).unwrap_or_default()))
                            .transpose()?;
                        changes.push(set(&["map"], text));
                    }
                    None => {
                        // Replace keeps the `map` entries the new content
                        // accepts and removes the rest, saying so (ADR 0037 §7).
                        if let Some(content) = &content {
                            for (key, value) in &read.map {
                                let shown = value
                                    .as_ref()
                                    .map_or(String::new(), |v| format!(" = \"{v}\""));
                                let why = if read.interface.port(key).is_none() {
                                    Some(format!("`{key}` is no port of the slot's interface"))
                                } else if value
                                    .as_ref()
                                    .is_some_and(|v| !content.ports.iter().any(|p| p.name == *v))
                                {
                                    Some(format!("`{load}` has no such port"))
                                } else {
                                    None
                                };
                                if let Some(why) = why {
                                    changes.push(set(&["map", key], None));
                                    self.notes.push(format!("removed map.{key}{shown}: {why}"));
                                }
                            }
                        }
                    }
                }
                match values {
                    Some(values) => {
                        let text = (!values.is_empty())
                            .then(|| json_text(&serde_json::to_value(values).unwrap_or_default()))
                            .transpose()?;
                        changes.push(set(&["set"], text));
                    }
                    None => {
                        if let Some(content) = &content {
                            for key in &read.set {
                                if !content.settable.contains(key) {
                                    changes.push(set(&["set", key], None));
                                    self.notes.push(format!(
                                        "removed set.{key}: `{load}` has no such parameter"
                                    ));
                                }
                            }
                        }
                    }
                }
                if read.seed && !crate::is_project_path(load) {
                    changes.push(set(&["seed"], None));
                    self.notes
                        .push(format!("removed seed: `{load}` is no project"));
                }
            }
            SlotEdit::Unload => {
                if read.load.is_none() {
                    return Err(bad(format!("`{slot}` is empty already")));
                }
                changes.push(set(&["load"], None));
                if read.seed {
                    changes.push(set(&["seed"], None));
                    self.notes
                        .push("removed seed: the slot is empty".to_owned());
                }
            }
            SlotEdit::Voices(value) => {
                changes.push(set(&["voices"], voices_text(value)?));
            }
            SlotEdit::Map(map) => {
                for (key, value) in map {
                    if read.interface.port(key).is_none() {
                        return Err(bad(format!(
                            "`map.{key}`: `{key}` is not a port or parameter of the slot's interface"
                        )));
                    }
                    if !matches!(
                        value,
                        serde_json::Value::String(_) | serde_json::Value::Bool(false)
                    ) {
                        return Err(bad(format!("`map.{key}`: a content name or false")));
                    }
                }
                let text = (!map.is_empty())
                    .then(|| json_text(&serde_json::to_value(map).unwrap_or_default()))
                    .transpose()?;
                changes.push(set(&["map"], text));
            }
            SlotEdit::Interface {
                add,
                remove,
                rename,
                retype,
                remove_wires,
                detach,
                template,
            } => {
                // ADR 0037, editable insides: the slot's own inside's exports
                // follow a removal or a rename (content name → new or none).
                let inside = self.own_inside(slot, read.load.as_deref());
                let mut synced: Vec<(String, Option<String>)> = Vec::new();
                let mut ports: Vec<InterfacePort> = read.interface.ports.clone();
                let mut own = read.own.clone();
                let mut removed = read.remove.clone();
                let template_has = |name: &str| {
                    read.template
                        .as_ref()
                        .is_some_and(|t| t.port(name).is_some())
                };
                let conns = map(&self.text, &Scheme::LEVEL)
                    .map_err(|e| refused("does-not-load", e))?
                    .conns;
                let wired = |name: &str| -> Vec<(String, String)> {
                    let end = format!("{slot}.{name}");
                    conns
                        .iter()
                        .filter(|c| c.from == end || c.to == end)
                        .map(|c| (c.from.clone(), c.to.clone()))
                        .collect()
                };
                // The level's `[exports]` naming a port: not removed with it.
                let exports_text = self.text.clone();
                let exports_on = |name: &str| exported(&exports_text, &format!("{slot}.{name}"));
                // A renamed port's wires still name it by its old name here.
                let mut was: BTreeMap<String, String> = BTreeMap::new();
                // Drops `name` from the interface: its own entry, and for a
                // template's port a `remove` entry.
                let forget = |name: &str,
                              own: &mut BTreeMap<String, Role>,
                              removed: &mut Vec<String>,
                              changes: &mut Vec<Change>| {
                    if let Some(role) = own.remove(name) {
                        changes.push(set(&["slot", role_key(role), name], None));
                    }
                    if template_has(name) && !removed.iter().any(|r| r == name) {
                        removed.push(name.to_owned());
                    }
                };
                let mut cut: Vec<(String, String)> = Vec::new();
                for name in remove {
                    if !ports.iter().any(|p| p.name == *name) {
                        return Err(bad(format!(
                            "`{name}` is not a port or parameter of `{slot}`"
                        )));
                    }
                    let named = exports_on(name);
                    if !named.is_empty() {
                        return Err(refused(
                            "in-use",
                            format!(
                                "`{slot}.{name}` is not removed: the level's [exports] name it ({}); edit them first",
                                named.join(", ")
                            ),
                        ));
                    }
                    let on = wired(name);
                    if !on.is_empty() && !remove_wires {
                        let named: Vec<String> =
                            on.iter().map(|(f, t)| format!("{f} → {t}")).collect();
                        return Err(refused(
                            "in-use",
                            format!(
                                "`{slot}.{name}` is not removed: wires name it ({}); remove them too with removeWires",
                                named.join(", ")
                            ),
                        ));
                    }
                    for (from, to) in on {
                        if cut.contains(&(from.clone(), to.clone())) {
                            continue;
                        }
                        cut.push((from.clone(), to.clone()));
                        before.extend(self.op(&crate::patch::Op::ConnectionRemove {
                            from,
                            to,
                            edits: None,
                        })?);
                    }
                    forget(name, &mut own, &mut removed, &mut changes);
                    if inside.is_some() {
                        let content = read
                            .map
                            .iter()
                            .find(|(k, _)| k == name)
                            .map_or_else(|| Some(name.clone()), |(_, v)| v.clone());
                        // The export goes only when no port left matches it
                        // (another may reach it through its `map`).
                        let candidate =
                            |p: &InterfacePort| match read.map.iter().find(|(k, _)| *k == p.name) {
                                Some((_, value)) => value.clone(),
                                None => Some(p.name.clone()),
                            };
                        let shared = ports
                            .iter()
                            .filter(|p| p.name != *name && !remove.contains(&p.name))
                            .any(|p| candidate(p) == content);
                        if let Some(content) = content
                            && !shared
                        {
                            synced.push((content, None));
                        }
                    }
                    if read.map.iter().any(|(k, _)| k == name) {
                        changes.push(set(&["map", name], None));
                    }
                    if read.values.iter().any(|k| k == name) {
                        changes.push(set(&[name], None));
                    }
                    ports.retain(|p| p.name != *name);
                    self.follow.push((format!("{slot}.{name}"), None));
                }
                // One op renames each port once: a new name that another
                // rename of the op takes from or gives away would chain them.
                for new in rename.values() {
                    if rename.contains_key(new) {
                        return Err(bad(format!(
                            "`{new}` is renamed and renamed to in one op: chain renames as separate ops"
                        )));
                    }
                }
                // Removals come before renames (a rename may take a removed name).
                let mut exclude = read.exclude.clone();
                exclude.retain(|n| !remove.contains(n));
                for (old, new) in rename {
                    let Some(port) = ports.iter().find(|p| p.name == *old).cloned() else {
                        return Err(bad(format!(
                            "`{old}` is not a port or parameter of `{slot}`"
                        )));
                    };
                    if let Some(problem) = name_problem(new) {
                        return Err(bad(problem));
                    }
                    if ports.iter().any(|p| p.name == *new) {
                        return Err(bad(format!("`{slot}` already has `{new}`")));
                    }
                    // The new name takes the old one's place in each table.
                    let place = |path: &[&str]| key_index(&self.text, slot, path);
                    let entry_at = place(&["slot", role_key(port.role), old]);
                    forget(old, &mut own, &mut removed, &mut changes);
                    let renamed = InterfacePort {
                        name: new.clone(),
                        ..port.clone()
                    };
                    removed.retain(|r| r != new);
                    let mut declared = set(
                        &["slot", role_key(port.role), new],
                        Some(port_text(&renamed)),
                    );
                    declared.at = entry_at;
                    changes.push(declared);
                    own.insert(new.clone(), port.role);
                    if let Some((_, value)) = read.map.iter().find(|(k, _)| k == old) {
                        let map_at = place(&["map", old]);
                        changes.push(set(&["map", old], None));
                        // Renamed back to the content's own name: matched by
                        // name again, no entry needed.
                        if value.as_deref() != Some(new.as_str()) {
                            let text = match value {
                                Some(v) => json_text(&serde_json::json!(v))?,
                                None => "false".to_owned(),
                            };
                            let mut moved = set(&["map", new], Some(text));
                            moved.at = map_at;
                            changes.push(moved);
                        }
                    } else if inside.is_some() {
                        // Its own inside: the export is renamed with it, and the
                        // `map` values naming it follow (other ports reaching it).
                        synced.push((old.clone(), Some(new.clone())));
                        for (key, value) in &read.map {
                            if value.as_deref() != Some(old.as_str()) || remove.contains(key) {
                                continue;
                            }
                            if rename.contains_key(key) {
                                return Err(bad(format!(
                                    "`map.{key}` names `{old}`, renamed here: rename `{key}` in a separate op"
                                )));
                            }
                            changes.push(set(
                                &["map", key],
                                Some(json_text(&serde_json::json!(new))?),
                            ));
                        }
                    } else if let Some(load) = &read.load
                        && (self.ctx.content)(load).is_some_and(|c| {
                            c.ports
                                .iter()
                                .any(|p| p.name == *old && p.role == port.role)
                        })
                    {
                        // Matched by name: the new name keeps taking the content's
                        // old one, so the plan does not change (ADR 0037 test 4).
                        changes.push(set(
                            &["map", new],
                            Some(json_text(&serde_json::json!(old))?),
                        ));
                        self.notes.push(format!(
                            "map.{new} = \"{old}\" written: `{load}` keeps its name"
                        ));
                    }
                    was.insert(new.clone(), old.clone());
                    for name in exclude.iter_mut().filter(|n| *n == old) {
                        name.clone_from(new);
                    }
                    if read.values.iter().any(|k| k == old) {
                        let mut doc: DocumentMut = self
                            .text
                            .parse()
                            .map_err(|_| refused("does-not-load", "the file does not parse"))?;
                        let value = entry(&mut doc, slot).and_then(|t| t.read(old).0);
                        let value_at = place(&[old]);
                        changes.push(set(&[old], None));
                        let mut moved = set(&[new], value);
                        moved.at = value_at;
                        changes.push(moved);
                    }
                    wires.insert(old.clone(), new.clone());
                    ports.retain(|p| p.name != *old);
                    ports.push(renamed);
                }
                for port in add {
                    if ports.iter().any(|p| p.name == port.name) {
                        return Err(bad(format!("`{slot}` already has `{}`", port.name)));
                    }
                    let declared = interface_port(port, None)?;
                    removed.retain(|r| *r != port.name);
                    changes.push(set(
                        &["slot", role_key(declared.role), &declared.name],
                        Some(port_text(&declared)),
                    ));
                    own.insert(declared.name.clone(), declared.role);
                    ports.push(declared);
                }
                for port in retype {
                    let Some(existing) = ports.iter().find(|p| p.name == port.name).cloned() else {
                        return Err(bad(format!(
                            "`{}` is not a port or parameter of `{slot}`",
                            port.name
                        )));
                    };
                    let declared = interface_port(port, Some(&existing))?;
                    if let Some(role) = own.get(&declared.name).copied()
                        && role != declared.role
                    {
                        changes.push(set(&["slot", role_key(role), &declared.name], None));
                    }
                    let original = was.get(&declared.name).unwrap_or(&declared.name);
                    if declared.role != existing.role && !wired(original).is_empty() {
                        return Err(refused(
                            "in-use",
                            format!(
                                "`{slot}.{}` keeps its direction while wires name it; remove them first",
                                declared.name
                            ),
                        ));
                    }
                    changes.push(set(
                        &["slot", role_key(declared.role), &declared.name],
                        Some(port_text(&declared)),
                    ));
                    own.insert(declared.name.clone(), declared.role);
                    ports.retain(|p| p.name != declared.name);
                    ports.push(declared);
                }
                if let Some(name) = &inside
                    && !synced.is_empty()
                {
                    before.extend(self.sync_inside(name, &synced)?);
                }
                if exclude != read.exclude {
                    let text = (!exclude.is_empty())
                        .then(|| json_text(&serde_json::json!(exclude)))
                        .transpose()?;
                    changes.push(set(&["snapshot_exclude"], text));
                }
                if removed != read.remove {
                    let text = (!removed.is_empty())
                        .then(|| json_text(&serde_json::json!(removed)))
                        .transpose()?;
                    changes.push(set(&["slot", "remove"], text));
                }
                if detach || template.is_some() {
                    if !(add.is_empty()
                        && remove.is_empty()
                        && rename.is_empty()
                        && retype.is_empty())
                    {
                        return Err(bad(
                            "`detach` and `template` stand alone in a slot.interface op",
                        ));
                    }
                    let text = match template {
                        Some(name) => {
                            let known = if name.starts_with(crate::slot::LIBRARY_TEMPLATE) {
                                crate::slot::library_template(name).is_some()
                            } else {
                                self.ctx.templates.contains_key(name)
                            };
                            if !known {
                                return Err(bad(format!("no interface `{name}`")));
                            }
                            json_text(&serde_json::json!(name))?
                        }
                        None => {
                            if read.from.is_none() {
                                return Err(bad(format!(
                                    "`{slot}` has no template to detach from"
                                )));
                            }
                            interface_text(&read.interface)
                        }
                    };
                    changes = vec![set(&["slot"], Some(text))];
                }
                if changes.is_empty() && before.is_empty() {
                    return Err(bad("the slot.interface op changes nothing"));
                }
            }
        }
        Ok(SlotDone {
            changes,
            wires,
            before,
        })
    }
}
