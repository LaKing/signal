//! The edits of each operation ([`Patching`]).

use std::collections::BTreeMap;

use toml_edit::{Document, DocumentMut, InlineTable, Item as TomlItem, Table, Value};

use super::entries::{
    Edits, add_connection, add_instance, add_position, connection_pair, cut_connection,
    cut_connection_of, forward, instance_pair, positions_pair, remove_instance, remove_position,
    scale_connection,
};

use super::ops::{Layout, Op};
use super::replay::{relocate, run_checked, run_relocated};

use super::text::{Map, Scheme, map, positions_scheme, value_number};
use super::{Context, PatchError, bad, inside, refused, slot};
use crate::schematic::read_positions;

use crate::write::number;

// The ops.

pub(super) struct Patching<'a> {
    pub(super) text: String,
    pub(super) positions: Option<String>,
    pub(super) positions_changed: bool,
    pub(super) ctx: &'a Context<'a>,
    pub(super) notes: Vec<String>,
    pub(super) renamed: Vec<(String, String)>,
    pub(super) made: Vec<(String, String)>,
    pub(super) follow: Vec<(String, Option<String>)>,
    /// The other files written, by path: (as read, as now).
    pub(super) files: BTreeMap<String, (Option<String>, Option<String>)>,
}

pub(super) fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn coordinate(value: Option<f64>, key: &str) -> Result<Option<i64>, PatchError> {
    match value {
        None => Ok(None),
        Some(v) if v.is_finite() && v.abs() <= 1e9 => Ok(Some(v.round() as i64)),
        Some(_) => Err(bad(format!("`{key}` must be a finite number, at most 1e9"))),
    }
}

pub(super) fn written(e: String) -> PatchError {
    refused("write-failed", e)
}

pub(super) fn rendered(key: &str, value: Value) -> String {
    let mut doc = DocumentMut::new();
    doc.insert(key, TomlItem::Value(value));
    let text = doc.to_string();
    text.strip_suffix('\n').unwrap_or(&text).to_owned()
}

/// `name = { module = "…", <params in declared order> }`.
fn instance_entry(
    name: &str,
    module: &str,
    params: &BTreeMap<String, f64>,
    order: &[String],
) -> String {
    let mut table = InlineTable::new();
    table.insert("module", Value::from(module));
    for key in order.iter().filter(|k| params.contains_key(*k)) {
        table.insert(key, number(params[key]));
    }
    for (key, value) in params.iter().filter(|(k, _)| !order.contains(k)) {
        table.insert(key, number(*value));
    }
    rendered(name, Value::InlineTable(table))
}

fn connection_entry(aot: bool, from: &str, to: &str, scale: Option<f64>) -> String {
    let scale = scale.filter(|s| *s != 1.0);
    if aot {
        let mut table = Table::new();
        table.insert("from", toml_edit::value(from));
        table.insert("to", toml_edit::value(to));
        if let Some(s) = scale {
            table.insert("scale", TomlItem::Value(number(s)));
        }
        let mut doc = DocumentMut::new();
        let mut array = toml_edit::ArrayOfTables::new();
        array.push(table);
        let mut wiring = Table::new();
        wiring.set_implicit(true);
        wiring.insert("connections", TomlItem::ArrayOfTables(array));
        doc.insert("wiring", TomlItem::Table(wiring));
        let text = doc.to_string();
        return text.trim_end_matches('\n').to_owned();
    }
    let mut table = InlineTable::new();
    table.insert("from", Value::from(from));
    table.insert("to", Value::from(to));
    if let Some(s) = scale {
        table.insert("scale", number(s));
    }
    rendered("x", Value::InlineTable(table))
        .strip_prefix("x = ")
        .unwrap_or_default()
        .to_owned()
}

/// An instance entry's module and numeric parameters.
fn instance_fields(t: &str, name: &str) -> (String, BTreeMap<String, f64>) {
    let mut module = String::new();
    let mut params = BTreeMap::new();
    if let Ok(doc) = Document::parse(t)
        && let Some(entry) = doc
            .get("instances")
            .and_then(TomlItem::as_table_like)
            .and_then(|i| i.get(name))
            .and_then(TomlItem::as_table_like)
    {
        for (key, item) in entry.iter() {
            match key {
                "module" => module = item.as_str().unwrap_or_default().to_owned(),
                "gpu" => {}
                _ => {
                    if let Some(v) = item.as_value().and_then(value_number) {
                        params.insert(key.to_owned(), v);
                    }
                }
            }
        }
    }
    (module, params)
}

impl Patching<'_> {
    pub(super) fn level_map(&self) -> Result<Map, PatchError> {
        map(&self.text, &Scheme::LEVEL).map_err(|e| refused("does-not-load", e))
    }

    /// Where `name` is drawn at this level: none when `ui/schematic.toml` is
    /// missing or does not read (only an edit of it then fails, in
    /// [`Self::layout`]).
    pub(super) fn position(&self, name: &str) -> Option<(i64, i64)> {
        let positions = read_positions(self.positions.as_deref()?).ok()?;
        positions.get(self.ctx.level)?.get(name).copied()
    }

    /// Edits `ui/schematic.toml` with `f`; returns the layout of the inverse.
    pub(super) fn layout(
        &mut self,
        f: impl FnOnce(&mut String, &mut Edits) -> Result<(), String>,
    ) -> Result<Layout, PatchError> {
        let created = self.positions.is_none();
        let mut text = self.positions.clone().unwrap_or_default();
        if !text.is_empty() {
            read_positions(&text).map_err(written)?;
        }
        let mut inv = Vec::new();
        f(&mut text, &mut inv).map_err(written)?;
        inv.reverse();
        self.positions = Some(text);
        self.positions_changed = true;
        Ok(Layout {
            edits: inv,
            created,
        })
    }

    /// Untrusted layout edits, checked by the forward-pair rule; `adds`: the
    /// op holds `name` after them.
    fn checked_layout(
        &mut self,
        layout: &Layout,
        name: &str,
        adds: bool,
    ) -> Result<Layout, PatchError> {
        let level = self.ctx.level;
        let created = self.positions.is_none();
        let before = self.positions.clone().unwrap_or_default();
        let mut after = before.clone();
        let inverse = run_checked(&mut after, &positions_scheme(level), &layout.edits)?;
        if !after.is_empty() {
            read_positions(&after).map_err(bad)?;
        }
        let (with, without) = if adds {
            (&after, &before)
        } else {
            (&before, &after)
        };
        if !positions_pair(with, without, level, name) {
            return Err(bad("the layout edits are not this op's position"));
        }
        self.positions = (!(layout.created && after.is_empty())).then_some(after);
        self.positions_changed = true;
        Ok(Layout {
            edits: inverse,
            created,
        })
    }

    pub(super) fn op(&mut self, op: &Op) -> Result<Vec<Op>, PatchError> {
        // ADR 0046 §7: a slot deleted takes its part with it, in the same
        // patch; the undo gives it back byte for byte. Only the forward op:
        // an inverse (`edits`) carries its own `panel.restore` (the redo of
        // a deletion's undo), or undoes a `slot.add`, whose slot had no
        // part when it was added.
        let slot_removed = match op {
            Op::InstanceRemove {
                name, edits: None, ..
            } if slot::is_slot(&self.text, name) => Some(name.clone()),
            _ => None,
        };
        let mut inverse = self.op_one(op)?;
        if let Some(slot) = slot_removed
            && let Some(restore) = self.remove_part(&slot)?
        {
            inverse.push(restore);
        }
        Ok(inverse)
    }

    fn op_one(&mut self, op: &Op) -> Result<Vec<Op>, PatchError> {
        let level = self.ctx.level;
        let one = match op {
            Op::InstanceAdd {
                name,
                module,
                params,
                x,
                y,
                edits: None,
                ..
            } => {
                if !valid_name(name) {
                    return Err(bad(format!("`{name}`: a name is [a-z][a-z0-9_]*")));
                }
                if self.level_map()?.entries.iter().any(|e| &e.name == name) {
                    return Err(bad(format!("the level already has an instance `{name}`")));
                }
                let order = (self.ctx.module)(module)
                    .ok_or_else(|| refused("unknown-module", format!("no module `{module}`")))?;
                if params.values().any(|v| !v.is_finite()) {
                    return Err(bad("parameter values must be finite"));
                }
                let (x, y) = (coordinate(*x, "x")?, coordinate(*y, "y")?);
                let entry = instance_entry(name, module, params, &order);
                let mut inv = Vec::new();
                add_instance(&mut self.text, &Scheme::LEVEL, &entry, &mut inv).map_err(written)?;
                inv.reverse();
                let layout = match (x, y) {
                    (Some(x), Some(y)) => {
                        Some(self.layout(|t, inv| add_position(t, level, name, x, y, inv))?)
                    }
                    (None, None) => None,
                    _ => return Err(bad("a position needs both `x` and `y`")),
                };
                Ok(Op::InstanceRemove {
                    name: name.clone(),
                    edits: Some(inv),
                    layout,
                })
            }
            Op::InstanceRemove {
                name, edits: None, ..
            } => {
                if !self.level_map()?.entries.iter().any(|e| &e.name == name) {
                    return Err(refused(
                        "unknown-instance",
                        format!("no instance `{name}` at this level"),
                    ));
                }
                let (module, params) = instance_fields(&self.text, name);
                let position = self.position(name);
                let mut inv = Vec::new();
                remove_instance(&mut self.text, name, &mut inv).map_err(written)?;
                inv.reverse();
                let layout = match position {
                    Some(_) => Some(self.layout(|t, inv| remove_position(t, level, name, inv))?),
                    None => None,
                };
                Ok(Op::InstanceAdd {
                    name: name.clone(),
                    module,
                    params,
                    x: position.map(|p| p.0 as f64),
                    y: position.map(|p| p.1 as f64),
                    edits: Some(inv),
                    layout,
                })
            }
            Op::ConnectionAdd {
                from,
                to,
                scale,
                edits: None,
            } => {
                let m = self.level_map()?;
                for end in [from, to] {
                    let (instance, port) = end
                        .split_once('.')
                        .ok_or_else(|| bad(format!("`{end}` is not `instance.port`")))?;
                    if port.is_empty() {
                        return Err(bad(format!("`{end}` is not `instance.port`")));
                    }
                    if !m.entries.iter().any(|e| e.name == instance) {
                        return Err(refused(
                            "unknown-instance",
                            format!("no instance `{instance}` at this level"),
                        ));
                    }
                }
                if scale.is_some_and(|s| !s.is_finite()) {
                    return Err(bad("`scale` must be a finite number"));
                }
                if m.conns.iter().any(|c| &c.from == from && &c.to == to) {
                    return Err(bad(format!("{from} → {to} is already connected")));
                }
                // ADR 0054: one connection per input; summing and merging are modules.
                if let Some(c) = m.conns.iter().find(|c| &c.to == to) {
                    return Err(refused(
                        "fan-in",
                        format!(
                            "{to} already takes {}: one input takes one connection (sum with std.add or std.mix, merge events with std.merge)",
                            c.from
                        ),
                    ));
                }
                // ADR 0054 (2026-11-05): a parameter its control sets takes no connection besides.
                if !self.ctx.level.is_empty()
                    && let Some(name) = inside::parameter_export_onto(&self.text, to)
                {
                    return Err(refused(
                        "fan-in",
                        format!(
                            "{to} is set by the parameter `{name}`'s control: a parameter takes its control or one connection (a std.const for the control and a std.add join them)"
                        ),
                    ));
                }
                let entry = connection_entry(m.aot, from, to, *scale);
                let mut inv = Vec::new();
                add_connection(&mut self.text, &entry, &mut inv).map_err(written)?;
                inv.reverse();
                Ok(Op::ConnectionRemove {
                    from: from.clone(),
                    to: to.clone(),
                    edits: Some(inv),
                })
            }
            Op::ConnectionRemove {
                from,
                to,
                edits: None,
            } => {
                let m = self.level_map()?;
                let k = m
                    .conns
                    .iter()
                    .position(|c| &c.from == from && &c.to == to)
                    .ok_or_else(|| bad(format!("no connection {from} → {to}")))?;
                let scale = m.conns[k].scale;
                let mut inv = Vec::new();
                cut_connection(&mut self.text, k, &mut inv).map_err(written)?;
                inv.reverse();
                Ok(Op::ConnectionAdd {
                    from: from.clone(),
                    to: to.clone(),
                    scale,
                    edits: Some(inv),
                })
            }
            Op::ConnectionScale {
                from,
                to,
                scale,
                edits: None,
            } => {
                if !scale.is_finite() {
                    return Err(bad("`scale` must be a finite number"));
                }
                let m = self.level_map()?;
                let k = m
                    .conns
                    .iter()
                    .position(|c| &c.from == from && &c.to == to)
                    .ok_or_else(|| bad(format!("no connection {from} → {to}")))?;
                let old = m.conns[k].scale.unwrap_or(1.0);
                let mut inv = Vec::new();
                let new = (*scale != 1.0).then_some(*scale);
                scale_connection(&mut self.text, k, new, &mut inv).map_err(written)?;
                inv.reverse();
                Ok(Op::ConnectionScale {
                    from: from.clone(),
                    to: to.clone(),
                    scale: old,
                    edits: Some(inv),
                })
            }
            // Untrusted edits: the gap checks, then the forward-pair rule.
            Op::InstanceAdd {
                name,
                edits: Some(edits),
                layout,
                ..
            } => {
                let before = self.text.clone();
                let inv = run_checked(&mut self.text, &Scheme::LEVEL, edits)?;
                if !instance_pair(&self.text, &before, name) {
                    return Err(bad(format!("the edits are not instance.add `{name}`")));
                }
                let layout = layout
                    .as_ref()
                    .map(|l| self.checked_layout(l, name, true))
                    .transpose()?;
                Ok(Op::InstanceRemove {
                    name: name.clone(),
                    edits: Some(inv),
                    layout,
                })
            }
            Op::InstanceRemove {
                name,
                edits: Some(edits),
                layout,
            } => {
                let before = self.text.clone();
                let (module, params) = instance_fields(&before, name);
                let position = self.position(name);
                let inv = run_checked(&mut self.text, &Scheme::LEVEL, edits)?;
                if !instance_pair(&before, &self.text, name) {
                    return Err(bad(format!("the edits are not instance.remove `{name}`")));
                }
                let layout = layout
                    .as_ref()
                    .map(|l| self.checked_layout(l, name, false))
                    .transpose()?;
                Ok(Op::InstanceAdd {
                    name: name.clone(),
                    module,
                    params,
                    x: position.map(|p| p.0 as f64),
                    y: position.map(|p| p.1 as f64),
                    edits: Some(inv),
                    layout,
                })
            }
            Op::ConnectionAdd {
                from,
                to,
                scale,
                edits: Some(edits),
            } => {
                let before = self.text.clone();
                let inv = run_checked(&mut self.text, &Scheme::LEVEL, edits)?;
                let m = self.level_map()?;
                let k = cut_connection_of(&inv)
                    .filter(|k| {
                        m.conns
                            .get(*k)
                            .is_some_and(|c| &c.from == from && &c.to == to)
                    })
                    .ok_or_else(|| bad(format!("the edits do not add {from} → {to}")))?;
                if !connection_pair(&self.text, &before, k) {
                    return Err(bad(format!(
                        "the edits are not connection.add {from} → {to}"
                    )));
                }
                let _ = scale;
                Ok(Op::ConnectionRemove {
                    from: from.clone(),
                    to: to.clone(),
                    edits: Some(inv),
                })
            }
            Op::ConnectionRemove {
                from,
                to,
                edits: Some(edits),
            } => {
                let (edits, relocated) = relocate(&self.text, edits);
                let edits = &edits;
                let before = self.text.clone();
                let m = self.level_map()?;
                let inv = run_relocated(&mut self.text, &Scheme::LEVEL, edits, relocated)?;
                let k = cut_connection_of(edits)
                    .filter(|k| {
                        m.conns
                            .get(*k)
                            .is_some_and(|c| &c.from == from && &c.to == to)
                    })
                    .ok_or_else(|| bad(format!("the edits do not remove {from} → {to}")))?;
                let scale = m.conns[k].scale;
                if !connection_pair(&before, &self.text, k) {
                    return Err(bad(format!(
                        "the edits are not connection.remove {from} → {to}"
                    )));
                }
                Ok(Op::ConnectionAdd {
                    from: from.clone(),
                    to: to.clone(),
                    scale,
                    edits: Some(inv),
                })
            }
            Op::ConnectionScale {
                from,
                to,
                scale,
                edits: Some(edits),
            } => {
                let (edits, relocated) = relocate(&self.text, edits);
                let edits = &edits;
                let before = self.text.clone();
                let m = self.level_map()?;
                let inv = run_relocated(&mut self.text, &Scheme::LEVEL, edits, relocated)?;
                let k = cut_connection_of(edits)
                    .filter(|k| {
                        m.conns
                            .get(*k)
                            .is_some_and(|c| &c.from == from && &c.to == to)
                    })
                    .ok_or_else(|| bad(format!("the edits do not scale {from} → {to}")))?;
                let old = m.conns[k].scale;
                let new = (*scale != 1.0).then_some(*scale);
                let ok = forward(&before, |t, inv| scale_connection(t, k, new, inv)).as_deref()
                    == Some(self.text.as_str())
                    || forward(&self.text, |t, inv| scale_connection(t, k, old, inv)).as_deref()
                        == Some(before.as_str());
                if !ok
                    || self
                        .level_map()?
                        .conns
                        .get(k)
                        .is_none_or(|c| &c.from != from || &c.to != to)
                {
                    return Err(bad(format!(
                        "the edits are not connection.scale {from} → {to}"
                    )));
                }
                Ok(Op::ConnectionScale {
                    from: from.clone(),
                    to: to.clone(),
                    scale: old.unwrap_or(1.0),
                    edits: Some(inv),
                })
            }
            Op::SlotAdd {
                name,
                slot,
                load,
                x,
                y,
            } => {
                if !valid_name(name) {
                    return Err(bad(format!("`{name}`: a name is [a-z][a-z0-9_]*")));
                }
                if self.level_map()?.entries.iter().any(|e| &e.name == name) {
                    return Err(bad(format!("the level already has an instance `{name}`")));
                }
                let (x, y) = (coordinate(*x, "x")?, coordinate(*y, "y")?);
                let entry = slot::slot_entry(name, slot, load.as_deref())?;
                let mut inv = Vec::new();
                add_instance(&mut self.text, &Scheme::LEVEL, &entry, &mut inv).map_err(written)?;
                inv.reverse();
                let layout = match (x, y) {
                    (Some(x), Some(y)) => {
                        Some(self.layout(|t, inv| add_position(t, level, name, x, y, inv))?)
                    }
                    (None, None) => None,
                    _ => return Err(bad("a position needs both `x` and `y`")),
                };
                Ok(Op::InstanceRemove {
                    name: name.clone(),
                    edits: Some(inv),
                    layout,
                })
            }
            Op::DeviceAdd {
                name,
                play,
                capture,
                role,
                x,
                y,
            } => {
                if !level.is_empty() {
                    return Err(bad(
                        "a device slot is a top-level instance of project.toml (ADR 0038 §3)",
                    ));
                }
                if !valid_name(name) {
                    return Err(bad(format!("`{name}`: a name is [a-z][a-z0-9_]*")));
                }
                if !crate::device::valid_role(role) {
                    return Err(bad(format!("`{role}`: a role is [a-z][a-z0-9_]*")));
                }
                let side = match (play, capture) {
                    (Some(play), None) => {
                        crate::device::planned_module(play).map_err(bad)?;
                        ("play", play)
                    }
                    (None, Some(capture)) => {
                        crate::device::planned_source(capture).map_err(bad)?;
                        ("capture", capture)
                    }
                    _ => return Err(bad("a device slot is added with `play` or `capture`")),
                };
                if self.level_map()?.entries.iter().any(|e| &e.name == name) {
                    return Err(bad(format!("the level already has an instance `{name}`")));
                }
                let (x, y) = (coordinate(*x, "x")?, coordinate(*y, "y")?);
                let mut device = InlineTable::new();
                device.insert(side.0, Value::from(side.1.as_str()));
                device.insert("role", Value::from(role.as_str()));
                let mut table = InlineTable::new();
                table.insert("device", Value::InlineTable(device));
                let entry = rendered(name, Value::InlineTable(table));
                let mut inv = Vec::new();
                add_instance(&mut self.text, &Scheme::LEVEL, &entry, &mut inv).map_err(written)?;
                inv.reverse();
                let layout = match (x, y) {
                    (Some(x), Some(y)) => {
                        Some(self.layout(|t, inv| add_position(t, level, name, x, y, inv))?)
                    }
                    (None, None) => None,
                    _ => return Err(bad("a position needs both `x` and `y`")),
                };
                Ok(Op::InstanceRemove {
                    name: name.clone(),
                    edits: Some(inv),
                    layout,
                })
            }
            Op::SlotLoad {
                slot,
                load,
                map,
                set,
            } => {
                let edit = slot::SlotEdit::Load {
                    load,
                    map: map.as_ref(),
                    set: set.as_ref(),
                };
                return self.slot_edit(slot, edit);
            }
            Op::SlotUnload { slot } => return self.slot_edit(slot, slot::SlotEdit::Unload),
            Op::SlotMap { slot, map } => return self.slot_edit(slot, slot::SlotEdit::Map(map)),
            Op::SlotVoices { slot, voices } => {
                return self.slot_edit(slot, slot::SlotEdit::Voices(voices));
            }
            Op::SlotInterface {
                slot,
                add,
                remove,
                rename,
                retype,
                remove_wires,
                detach,
                template,
                ..
            } => {
                let edit = slot::SlotEdit::Interface {
                    add,
                    remove,
                    rename,
                    retype,
                    remove_wires: *remove_wires,
                    detach: *detach,
                    template: template.as_deref(),
                };
                return self.slot_edit(slot, edit);
            }
            Op::SlotRestore {
                slot,
                changes,
                wires,
            } => {
                let (changes, wires) = self.restore(slot, changes, wires)?;
                Ok(Op::SlotRestore {
                    slot: slot.clone(),
                    changes,
                    wires,
                })
            }
            Op::SlotInside { slot, name } => return self.slot_inside(slot, name.as_deref()),
            Op::CompositeFile { name, text, was } => self.composite_file(name, text, was),
            Op::ExportConnect { role, name, port } => self.export_edit(true, *role, name, port),
            Op::ExportDisconnect { role, name, port } => self.export_edit(false, *role, name, port),
            Op::ExportRestore { changes } => self.export_restore(changes),
            Op::SlotGroup { instance, .. } => return self.slot_group(instance),
            Op::SlotUngroup { slot } => return self.slot_ungroup(slot),
            Op::SlotMake { slot, instances } => return self.slot_make(slot, instances),
            Op::LevelRestore { text, was } => self.level_restore(text, was),
            Op::PanelRestore { file, text, was } => self.panel_restore(file, text, was),
        };
        one.map(|op| vec![op])
    }
}
