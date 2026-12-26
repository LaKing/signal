//! Interfaces and slot entries written, unused definitions let go.

use toml_edit::{DocumentMut, Item as TomlItem, Value};

use super::read::{json_text, port_text};
use super::table::{Tab, entry};
use super::{Change, role_key};
use crate::patch::{PatchError, bad, written};
use crate::slot::{Interface, Role};

/// The place of the key at `path` of slot `slot`'s entry in `text` among
/// its table's keys, if it is there.
pub(super) fn key_index(text: &str, slot: &str, path: &[&str]) -> Option<usize> {
    let mut doc: DocumentMut = text.parse().ok()?;
    let (last, parents) = path.split_last()?;
    let mut tab = entry(&mut doc, slot)?;
    for key in parents {
        tab = tab.into_child(key, false)?;
    }
    tab.keys().iter().position(|k| k == last)
}

/// Every string of `text`'s `[exports]` equal to `end` (`slot.port`), by
/// the export's key path.
pub(super) fn exported(text: &str, end: &str) -> Vec<String> {
    fn walk(value: &toml::Value, path: &str, end: &str, found: &mut Vec<String>) {
        match value {
            toml::Value::String(s) if s == end => found.push(path.to_owned()),
            toml::Value::Array(items) => items.iter().for_each(|v| walk(v, path, end, found)),
            toml::Value::Table(t) => {
                for (k, v) in t {
                    walk(v, &format!("{path}.{k}"), end, found);
                }
            }
            _ => {}
        }
    }
    let mut found = Vec::new();
    if let Ok(table) = toml::from_str::<toml::Table>(text)
        && let Some(exports) = table.get("exports")
    {
        walk(exports, "exports", end, &mut found);
    }
    found
}

/// The interface as a slot's inline `slot` value, every port its own entry.
pub(crate) fn interface_text(interface: &Interface) -> String {
    let mut parts = Vec::new();
    for role in [Role::Input, Role::Output, Role::Parameter] {
        let entries: Vec<String> = interface
            .ports
            .iter()
            .filter(|p| p.role == role)
            .map(|p| format!("{} = {}", p.name, port_text(p)))
            .collect();
        if !entries.is_empty() {
            parts.push(format!("{} = {{ {} }}", role_key(role), entries.join(", ")));
        }
    }
    if parts.is_empty() {
        "{}".to_owned()
    } else {
        format!("{{ {} }}", parts.join(", "))
    }
}

/// Removes the table at `path` of `slot`'s entry when it is empty,
/// recording the inverse.
pub(super) fn prune(doc: &mut DocumentMut, slot: &str, path: &[&str], inverse: &mut Vec<Change>) {
    if let Some(tab) = entry(doc, slot) {
        prune_in(tab, path, inverse);
    }
}

/// Removes the table at `path` of `tab` when it is empty, recording the
/// inverse (its path relative to `tab`).
pub(in crate::patch) fn prune_in(mut tab: Tab<'_>, path: &[&str], inverse: &mut Vec<Change>) {
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    for key in parents {
        match tab.into_child(key, false) {
            Some(child) => tab = child,
            None => return,
        }
    }
    let empty = match tab.get(last) {
        Some(TomlItem::Value(Value::InlineTable(t))) => t.is_empty(),
        Some(TomlItem::Value(Value::Array(a))) => a.is_empty(),
        Some(TomlItem::Table(t)) => t.is_empty(),
        _ => false,
    };
    if empty {
        let (old, at) = tab.read(last);
        let decor = tab.decor(last);
        tab.write(last, None, None);
        inverse.push(Change {
            path: path.iter().map(|s| (*s).to_owned()).collect(),
            value: old,
            at,
            decor,
            was: None,
        });
    }
}

/// Every string in `item` equal to `from` (a wire's end, an export's
/// target) becomes `to`, keeping its spacing.
pub(super) fn rewrite(item: &mut TomlItem, from: &str, to: &str) {
    fn value(v: &mut Value, from: &str, to: &str) {
        match v {
            Value::String(s) if s.value() == from => {
                let decor = s.decor().clone();
                let mut new = toml_edit::Formatted::new(to.to_owned());
                *new.decor_mut() = decor;
                *s = new;
            }
            Value::Array(a) => {
                for v in a.iter_mut() {
                    value(v, from, to);
                }
            }
            Value::InlineTable(t) => {
                for (_, v) in t.iter_mut() {
                    value(v, from, to);
                }
            }
            _ => {}
        }
    }
    match item {
        TomlItem::Value(v) => value(v, from, to),
        TomlItem::Table(t) => {
            for (_, item) in t.iter_mut() {
                rewrite(item, from, to);
            }
        }
        TomlItem::ArrayOfTables(a) => {
            for t in a.iter_mut() {
                for (_, item) in t.iter_mut() {
                    rewrite(item, from, to);
                }
            }
        }
        TomlItem::None => {}
    }
}

/// The `slot.add` entry: `name = { slot = …, load = "…" }`.
pub(in crate::patch) fn slot_entry(
    name: &str,
    slot: &serde_json::Value,
    load: Option<&str>,
) -> Result<String, PatchError> {
    let slot_text = match slot {
        serde_json::Value::Null => "{}".to_owned(),
        serde_json::Value::String(_) | serde_json::Value::Object(_) => json_text(slot)?,
        _ => return Err(bad("`slot` is a template name or an interface table")),
    };
    let mut text = format!("{name} = {{ slot = {slot_text}");
    if let Some(load) = load {
        let load = load.trim();
        if load.is_empty() || load.len() > 1024 || load.chars().any(char::is_control) {
            return Err(bad(
                "`load` is a module reference or a project path, 1 to 1024 characters",
            ));
        }
        text.push_str(&format!(
            ", load = {}",
            json_text(&serde_json::json!(load))?
        ));
    }
    text.push_str(" }");
    // It must read as one entry.
    let doc: DocumentMut = format!("[instances]\n{text}\n")
        .parse()
        .map_err(|_| written(format!("the slot entry does not render: {text}")))?;
    let _ = doc;
    Ok(text)
}
