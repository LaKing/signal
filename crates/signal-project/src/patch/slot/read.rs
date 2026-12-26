//! A slot's ports, voices and map as its file writes them.

use std::collections::BTreeMap;

use serde::Deserialize;
use toml_edit::{DocumentMut, InlineTable, Item as TomlItem, Value};

use super::PortJson;
use super::table::{entry, item_text};
use crate::model::KINDS;
use crate::patch::{PatchError, bad, refused};
use crate::slot::{Field, Interface, InterfacePort, Role};

/// Whether the entry of `name` in `text` is a slot (has a `slot` key).
pub(in crate::patch) fn is_slot(text: &str, name: &str) -> bool {
    let Ok(mut doc) = text.parse::<DocumentMut>() else {
        return false;
    };
    entry(&mut doc, name).is_some_and(|t| t.get("slot").is_some())
}

/// A slot's `slot` key, read: the template it names, the names it removes,
/// its own entries (name → role) and the interface it resolves to.
pub(in crate::patch) struct Read {
    pub(super) from: Option<String>,
    pub(super) remove: Vec<String>,
    pub(super) own: BTreeMap<String, Role>,
    pub(in crate::patch) interface: Interface,
    pub(super) template: Option<Interface>,
    pub(in crate::patch) load: Option<String>,
    pub(in crate::patch) map: Vec<(String, Option<String>)>,
    pub(super) set: Vec<String>,
    pub(super) seed: bool,
    pub(super) values: Vec<String>,
    /// `snapshot_exclude` (ADR 0041 §8), names of the interface's parameters.
    pub(super) exclude: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct SlotOnly {
    pub(super) slot: toml::Spanned<crate::model::SlotSpec>,
}

pub(in crate::patch) fn read_slot(
    text: &str,
    name: &str,
    templates: &BTreeMap<String, Interface>,
) -> Result<Read, PatchError> {
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|_| refused("does-not-load", "the file does not parse"))?;
    let tab = entry(&mut doc, name).ok_or_else(|| {
        refused(
            "unknown-instance",
            format!("no instance `{name}` at this level"),
        )
    })?;
    let slot_text = tab
        .get("slot")
        .and_then(item_text)
        .ok_or_else(|| bad(format!("`{name}` is not a slot (it has no `slot` key)")))?;
    let spec: SlotOnly = toml::from_str(&format!("slot = {slot_text}\n"))
        .map_err(|e| bad(format!("{name}: its `slot` does not read: {}", e.message())))?;
    let spec = spec.slot.into_inner();
    let interface = crate::slot::resolve(&spec, 0, templates).map_err(|problems| {
        bad(format!(
            "{name}: its interface does not resolve: {}",
            problems
                .into_iter()
                .map(|(_, m)| m)
                .collect::<Vec<_>>()
                .join("; ")
        ))
    })?;
    let from = spec.from.as_ref().map(|f| f.get_ref().clone());
    let template = from.as_deref().and_then(|f| {
        if f.starts_with(crate::slot::LIBRARY_TEMPLATE) {
            crate::slot::library_template(f)
        } else {
            templates.get(f).cloned()
        }
    });
    let mut own = BTreeMap::new();
    for (role, table) in [
        (
            Role::Input,
            spec.inputs
                .keys()
                .map(|k| k.get_ref().clone())
                .collect::<Vec<_>>(),
        ),
        (
            Role::Output,
            spec.outputs.keys().map(|k| k.get_ref().clone()).collect(),
        ),
        (
            Role::Parameter,
            spec.parameters
                .keys()
                .map(|k| k.get_ref().clone())
                .collect(),
        ),
    ] {
        for key in table {
            own.insert(key, role);
        }
    }
    let load = tab
        .get("load")
        .and_then(TomlItem::as_str)
        .map(str::to_owned);
    let map_entries = |item: Option<&TomlItem>| -> Vec<(String, Option<String>)> {
        item.and_then(TomlItem::as_table_like)
            .map(|t| {
                t.iter()
                    .map(|(k, v)| (k.to_owned(), v.as_str().map(str::to_owned)))
                    .collect()
            })
            .unwrap_or_default()
    };
    let map = map_entries(tab.get("map"));
    let set = map_entries(tab.get("set"))
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    let values = tab
        .keys()
        .into_iter()
        .filter(|k| {
            ![
                "slot",
                "load",
                "map",
                "voices",
                "set",
                "seed",
                "snapshot_exclude",
            ]
            .contains(&k.as_str())
        })
        .collect();
    let exclude = tab
        .get("snapshot_exclude")
        .and_then(TomlItem::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    Ok(Read {
        from,
        remove: spec.remove.iter().map(|r| r.get_ref().clone()).collect(),
        own,
        interface,
        template,
        load,
        map,
        set,
        seed: tab.get("seed").is_some(),
        values,
        exclude,
    })
}

/// A port's declaration as TOML text, in its shortest form: `"audio"`,
/// `"events"` or `{ shape = …, rate = …, kind = …, unit = …, range = […], group = … }`.
pub(crate) fn port_text(port: &InterfacePort) -> String {
    let mut table = InlineTable::new();
    if port.role == Role::Parameter {
        if let Some(unit) = &port.unit {
            table.insert("unit", Value::from(unit.as_str()));
        }
        if let Some(group) = &port.group {
            table.insert("group", Value::from(group.as_str()));
        }
        table.fmt();
        return Value::InlineTable(table).to_string().trim().to_owned();
    }
    // ADR 0045 §9: a port with no inferred field is written typed.
    if let Some(auto) = port.auto.as_ref().filter(|a| !a.inferred.is_empty()) {
        return auto_text(port, auto);
    }
    let plain = port.unit.is_none()
        && port.range.is_none()
        && port.group.is_none()
        && port.voice.is_none()
        && port.rate == 1;
    let kind = crate::slot::kind_name(port.kind);
    match port.shape {
        signal_core::PortShape::Signal if plain => return format!("\"{kind}\""),
        signal_core::PortShape::Events if plain && kind == "generic" => {
            return "\"events\"".to_owned();
        }
        signal_core::PortShape::Events => {
            table.insert("shape", Value::from("events"));
        }
        signal_core::PortShape::Vector(n) => {
            let mut shape = InlineTable::new();
            shape.insert("vector", Value::from(i64::from(n)));
            table.insert("shape", Value::InlineTable(shape));
        }
        _ => {}
    }
    if port.rate != 1 {
        table.insert("rate", Value::from(i64::from(port.rate)));
    }
    if kind != "generic" {
        table.insert("kind", Value::from(kind));
    }
    if let Some(unit) = &port.unit {
        table.insert("unit", Value::from(unit.as_str()));
    }
    if let Some((min, max)) = port.range {
        let mut range = toml_edit::Array::new();
        range.push(crate::write::number(min));
        range.push(crate::write::number(max));
        table.insert("range", Value::Array(range));
    }
    if let Some(voice) = port.voice {
        table.insert("voice", Value::from(voice.name()));
    }
    if let Some(group) = &port.group {
        table.insert("group", Value::from(group.as_str()));
    }
    table.fmt();
    Value::InlineTable(table).to_string().trim().to_owned()
}

/// An auto port's declaration (ADR 0045 §9): `{}` with nothing pinned and
/// no group, else `{ auto = true, <pinned fields>, group = … }`, a pinned
/// "none" written `unit = ""` or `range = []`.
fn auto_text(port: &InterfacePort, auto: &crate::slot::Auto) -> String {
    let pinned = |field: Field| !auto.inferred.contains(&field);
    let mut table = InlineTable::new();
    if crate::slot::FIELDS.iter().all(|f| !pinned(*f)) && port.group.is_none() {
        return "{}".to_owned();
    }
    table.insert("auto", Value::from(true));
    if pinned(Field::Shape) {
        match port.shape {
            signal_core::PortShape::Events => {
                table.insert("shape", Value::from("events"));
            }
            signal_core::PortShape::Vector(n) => {
                let mut shape = InlineTable::new();
                shape.insert("vector", Value::from(i64::from(n)));
                table.insert("shape", Value::InlineTable(shape));
            }
            _ => {
                table.insert("shape", Value::from("signal"));
            }
        }
    }
    if pinned(Field::Rate) {
        table.insert("rate", Value::from(i64::from(port.rate)));
    }
    if pinned(Field::Kind) {
        table.insert("kind", Value::from(crate::slot::kind_name(port.kind)));
    }
    if pinned(Field::Unit) {
        table.insert("unit", Value::from(port.unit.as_deref().unwrap_or("")));
    }
    if pinned(Field::Range) {
        let mut range = toml_edit::Array::new();
        if let Some((min, max)) = port.range {
            range.push(crate::write::number(min));
            range.push(crate::write::number(max));
        }
        table.insert("range", Value::Array(range));
    }
    if let Some(group) = &port.group {
        table.insert("group", Value::from(group.as_str()));
    }
    table.fmt();
    Value::InlineTable(table).to_string().trim().to_owned()
}

/// `port` as an interface port, `base` the declaration it retypes (its
/// fields are kept where `port` gives none).
pub(super) fn interface_port(
    port: &PortJson,
    base: Option<&InterfacePort>,
) -> Result<InterfacePort, PatchError> {
    if let Some(problem) = name_problem(&port.name) {
        return Err(bad(problem));
    }
    let role = port.role.or(base.map(|b| b.role)).ok_or_else(|| {
        bad(format!(
            "`{}` needs a `role`: input, output or parameter",
            port.name
        ))
    })?;
    let shape = match &port.shape {
        None => base
            .filter(|b| b.role == role)
            .map_or(signal_core::PortShape::Signal, |b| b.shape),
        Some(serde_json::Value::String(s)) if s == "signal" => signal_core::PortShape::Signal,
        Some(serde_json::Value::String(s)) if s == "events" => signal_core::PortShape::Events,
        Some(serde_json::Value::Object(o)) => {
            match o.get("vector").and_then(serde_json::Value::as_u64) {
                Some(n) if n >= 1 && n <= u64::from(u32::MAX) && o.len() == 1 => {
                    signal_core::PortShape::Vector(n as u32)
                }
                _ => return Err(bad("a vector shape is {\"vector\": N}, N at least 1")),
            }
        }
        Some(other) => {
            return Err(bad(format!(
                "unknown shape {other}; shapes: \"signal\", \"events\", {{\"vector\": N}}"
            )));
        }
    };
    let kind = match &port.kind {
        Some(kind) if KINDS.contains(&kind.as_str()) => crate::slot::kind_of(kind),
        Some(kind) => {
            return Err(bad(format!(
                "unknown kind `{kind}`; kinds: {}",
                KINDS.join(", ")
            )));
        }
        None => base
            .filter(|b| b.role == role)
            .map_or(signal_core::PortKind::Generic, |b| b.kind),
    };
    let rate = port
        .rate
        .or(base.filter(|b| b.role == role).map(|b| b.rate))
        .unwrap_or(1);
    if rate == 0 {
        return Err(bad("a rate divisor is at least 1"));
    }
    if let Some([min, max]) = port.range
        && !(min.is_finite() && max.is_finite() && min <= max)
    {
        return Err(bad("a range is [min, max], finite, min ≤ max"));
    }
    let keep = |given: &Option<String>, kept: Option<&Option<String>>| {
        given.clone().or_else(|| kept.cloned().flatten())
    };
    let base = base.filter(|b| b.role == role);
    Ok(InterfacePort {
        name: port.name.clone(),
        role,
        shape: if role == Role::Parameter {
            signal_core::PortShape::Signal
        } else {
            shape
        },
        rate: if role == Role::Parameter { 1 } else { rate },
        kind: if role == Role::Parameter {
            signal_core::PortKind::Generic
        } else {
            kind
        },
        unit: keep(&port.unit, base.map(|b| &b.unit)),
        range: if role == Role::Parameter {
            None
        } else {
            port.range
                .map(|[a, b]| (a, b))
                .or(base.and_then(|b| b.range))
        },
        group: keep(&port.group, base.map(|b| &b.group)),
        auto: auto_of(port, base, role)?,
        voice: base.and_then(|b| b.voice),
    })
}

/// Whether `port` (an entry) gives field `field` a value: such a field is
/// pinned.
fn gives(port: &PortJson, field: Field) -> bool {
    match field {
        Field::Shape => port.shape.is_some(),
        Field::Rate => port.rate.is_some(),
        Field::Kind => port.kind.is_some(),
        Field::Unit => port.unit.is_some(),
        Field::Range => port.range.is_some(),
    }
}

/// The field `name` names in an `unpin` list.
fn field_named(name: &str) -> Option<Field> {
    match name {
        "shape" => Some(Field::Shape),
        "rate" => Some(Field::Rate),
        "kind" => Some(Field::Kind),
        "unit" => Some(Field::Unit),
        "range" => Some(Field::Range),
        _ => None,
    }
}

/// What makes the port `port` builds auto (ADR 0045 §9), `base` the
/// declaration it retypes: an `add` with `auto` infers every field it
/// gives no value; a `retype` of an auto port keeps it auto, the fields it
/// gives pinned; `unpin` makes those fields inferred (a typed port becomes
/// auto, every other field pinned at its effective value). A field both
/// given and unpinned, `auto` on a parameter or anything but `true`, and
/// an unknown field, are refused.
fn auto_of(
    port: &PortJson,
    base: Option<&InterfacePort>,
    role: Role,
) -> Result<Option<crate::slot::Auto>, PatchError> {
    let default_from = || crate::slot::AutoFrom {
        end: crate::slot::AutoEnd::Default,
        port: None,
    };
    let unpin = port.unpin.as_deref().unwrap_or(&[]);
    if role == Role::Parameter && (port.auto.is_some() || !unpin.is_empty()) {
        return Err(bad(format!(
            "`{}`: a parameter has no auto type (ADR 0045 §1)",
            port.name
        )));
    }
    if port.auto == Some(false) {
        return Err(bad(format!("`{}`: `auto` is true or absent", port.name)));
    }
    let mut unpinned = Vec::new();
    for name in unpin {
        let field = field_named(name).ok_or_else(|| {
            bad(format!(
                "`{}`: unknown field `{name}` to unpin; fields: shape, rate, kind, unit, range",
                port.name
            ))
        })?;
        if gives(port, field) {
            return Err(bad(format!(
                "`{}`: `{name}` is both given and unpinned",
                port.name
            )));
        }
        unpinned.push(field);
    }
    let base_auto = base
        .filter(|b| b.role == role && role != Role::Parameter)
        .and_then(|b| b.auto.as_ref());
    let inferred: Vec<Field> = crate::slot::FIELDS
        .iter()
        .copied()
        .filter(|&field| {
            if unpinned.contains(&field) {
                return true;
            }
            if gives(port, field) {
                return false;
            }
            match (port.auto, base_auto) {
                (Some(true), _) => true,
                (_, Some(auto)) => auto.inferred.contains(&field),
                (_, None) => false,
            }
        })
        .collect();
    let auto = port.auto == Some(true) || base_auto.is_some() || !unpinned.is_empty();
    Ok(auto.then(|| crate::slot::Auto {
        inferred,
        from: base_auto.map_or_else(default_from, |a| a.from.clone()),
    }))
}

pub(super) fn name_problem(name: &str) -> Option<String> {
    if !crate::patch::valid_name(name) {
        Some(format!("`{name}`: a port name is [a-z][a-z0-9_]*"))
    } else if name == "from" || name == "remove" {
        Some(format!(
            "`{name}` is reserved in a slot's interface and cannot name a port"
        ))
    } else {
        None
    }
}

/// A JSON value (a `slot` key or a `map`) as TOML text.
/// ADR 0044 §1, §7: `voices` as written from `slot.voices`'s value: a
/// count from 1 to 64 (`N`), `{ "count": N, "legato": bool }` (written
/// `N` without legato, `{ count = N, legato = true }` with it), or `null`
/// (`None`: removed).
pub(crate) fn voices_text(value: &serde_json::Value) -> Result<Option<String>, PatchError> {
    let count = |value: &serde_json::Value| {
        value
            .as_u64()
            .filter(|n| (1..=u64::from(crate::slot::MAX_VOICES)).contains(n))
            .ok_or_else(|| bad("`voices`: a count from 1 to 64"))
    };
    match value {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::Number(_) => Ok(Some(count(value)?.to_string())),
        serde_json::Value::Object(table) => {
            if let Some(key) = table
                .keys()
                .find(|k| !["count", "legato", "sleep"].contains(&k.as_str()))
            {
                return Err(bad(format!(
                    "`voices.{key}`: `slot.voices` writes `count`, `legato` and `sleep`"
                )));
            }
            let n = count(table.get("count").unwrap_or(&serde_json::Value::Null))?;
            let flag = |key: &str, default: bool| match table.get(key) {
                None => Ok(default),
                Some(serde_json::Value::Bool(b)) => Ok(*b),
                Some(_) => Err(bad(format!("`voices.{key}`: true or false"))),
            };
            let (legato, sleep) = (flag("legato", false)?, flag("sleep", true)?);
            let mut keys = Vec::new();
            if legato {
                keys.push("legato = true");
            }
            if !sleep {
                keys.push("sleep = false");
            }
            Ok(Some(if keys.is_empty() {
                n.to_string()
            } else {
                format!("{{ count = {n}, {} }}", keys.join(", "))
            }))
        }
        _ => Err(bad("`voices`: a count, `{count, legato, sleep}` or null")),
    }
}

pub(crate) fn json_text(value: &serde_json::Value) -> Result<String, PatchError> {
    fn convert(value: &serde_json::Value) -> Result<Value, PatchError> {
        Ok(match value {
            serde_json::Value::String(s) => Value::from(s.as_str()),
            serde_json::Value::Bool(b) => Value::from(*b),
            serde_json::Value::Number(n) => match n.as_f64() {
                Some(f) if f.is_finite() => crate::write::number(f),
                _ => return Err(bad("numbers must be finite")),
            },
            serde_json::Value::Array(items) => {
                let mut array = toml_edit::Array::new();
                for item in items {
                    array.push(convert(item)?);
                }
                Value::Array(array)
            }
            serde_json::Value::Object(fields) => {
                let mut table = InlineTable::new();
                for (key, item) in fields {
                    table.insert(key, convert(item)?);
                }
                table.fmt();
                Value::InlineTable(table)
            }
            serde_json::Value::Null => return Err(bad("null is no TOML value")),
        })
    }
    Ok(convert(value)?.to_string().trim().to_owned())
}
