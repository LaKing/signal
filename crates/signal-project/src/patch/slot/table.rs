//! A slot's entry, inline or as a table, and one change to it.

use toml_edit::{DocumentMut, InlineTable, Item as TomlItem, Table, Value};

use super::{Change, expected};
use crate::patch::{PatchError, bad, refused};

// A table of either form, edited in place.

pub(in crate::patch) enum Tab<'a> {
    Std(&'a mut Table),
    Inl(&'a mut InlineTable),
}

/// The TOML text of `item` as a value (a section as an inline table).
pub(in crate::patch) fn item_text(item: &TomlItem) -> Option<String> {
    match item {
        TomlItem::Value(value) => {
            let mut value = value.clone();
            value.decor_mut().clear();
            Some(value.to_string())
        }
        TomlItem::Table(table) => {
            let mut inline = table.clone().into_inline_table();
            inline.fmt();
            Some(Value::InlineTable(inline).to_string())
        }
        _ => None,
    }
}

/// `text` read as one TOML value.
pub(in crate::patch) fn parse_value(text: &str) -> Result<Value, PatchError> {
    let doc: DocumentMut = format!("v = {text}\n")
        .parse()
        .map_err(|_| bad(format!("`{text}` is not a TOML value")))?;
    let mut value = doc
        .get("v")
        .and_then(TomlItem::as_value)
        .cloned()
        .ok_or_else(|| bad(format!("`{text}` is not one TOML value")))?;
    value.decor_mut().clear();
    Ok(value)
}

impl Tab<'_> {
    pub(in crate::patch) fn keys(&self) -> Vec<String> {
        match self {
            Tab::Std(t) => t.iter().map(|(k, _)| k.to_owned()).collect(),
            Tab::Inl(t) => t.iter().map(|(k, _)| k.to_owned()).collect(),
        }
    }

    pub(in crate::patch) fn get(&self, key: &str) -> Option<&TomlItem> {
        match self {
            Tab::Std(t) => t.get(key),
            Tab::Inl(t) => toml_edit::TableLike::get(&**t, key),
        }
    }

    /// The key's value as written, and its place.
    pub(in crate::patch) fn read(&self, key: &str) -> (Option<String>, Option<usize>) {
        let at = self.keys().iter().position(|k| k == key);
        (self.get(key).and_then(item_text), at)
    }

    /// A section's key line as written around `key` and its value (see
    /// [`Change::decor`]); `None` in an inline table, or for a section.
    pub(in crate::patch) fn decor(&self, key: &str) -> Option<Vec<String>> {
        let Tab::Std(t) = self else {
            return None;
        };
        let value = t.get(key)?.as_value()?;
        let text = |raw: Option<&toml_edit::RawString>| {
            raw.and_then(toml_edit::RawString::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let leaf = t.key(key)?.leaf_decor();
        Some(vec![
            text(leaf.prefix()),
            text(leaf.suffix()),
            text(value.decor().prefix()),
            text(value.decor().suffix()),
        ])
    }

    /// Sets (or removes, `None`) `key`; an existing value keeps its spacing
    /// and trailing comment, a new one goes at `at` (else at the end).
    pub(super) fn write(&mut self, key: &str, value: Option<Value>, at: Option<usize>) {
        self.write_decorated(key, value, at, None);
    }

    /// [`Self::write`], a new key in a section written with `decor` (its
    /// line as it was, [`Change::decor`]).
    fn write_decorated(
        &mut self,
        key: &str,
        value: Option<Value>,
        at: Option<usize>,
        decor: Option<&[String]>,
    ) {
        match (self, value) {
            (Tab::Std(t), None) => {
                t.remove(key);
            }
            (Tab::Inl(t), None) => {
                let last = t.iter().last().map(|(k, _)| k.to_owned());
                if let Some(removed) = t.remove(key)
                    && last.as_deref() == Some(key)
                    && let Some((_, now_last)) = t.iter_mut().last()
                {
                    let suffix = removed.decor().suffix().cloned().unwrap_or_default();
                    now_last.decor_mut().set_suffix(suffix);
                }
            }
            (Tab::Std(t), Some(mut value)) => {
                if let Some(old) = t.get_mut(key).and_then(TomlItem::as_value_mut) {
                    *value.decor_mut() = old.decor().clone();
                    *old = value;
                    return;
                }
                if t.get(key).is_some() {
                    // A section replaced by a value.
                    t.remove(key);
                }
                let keys: Vec<String> = t.iter().map(|(k, _)| k.to_owned()).collect();
                let at = at.unwrap_or(keys.len()).min(keys.len());
                let tail: Vec<_> = keys[at..]
                    .iter()
                    .filter_map(|k| t.remove_entry(k))
                    .collect();
                match decor {
                    Some([kp, ks, vp, vs]) => {
                        let value = value.decorated(vp.as_str(), vs.as_str());
                        let new = toml_edit::Key::new(key)
                            .with_leaf_decor(toml_edit::Decor::new(kp.as_str(), ks.as_str()));
                        t.insert_formatted(&new, TomlItem::Value(value));
                    }
                    _ => {
                        t.insert(key, TomlItem::Value(value));
                    }
                }
                for (key, item) in tail {
                    t.insert_formatted(&key, item);
                }
            }
            (Tab::Inl(t), Some(mut value)) => {
                if let Some(old) = t.get_mut(key) {
                    *value.decor_mut() = old.decor().clone();
                    *old = value;
                    return;
                }
                let keys: Vec<String> = t.iter().map(|(k, _)| k.to_owned()).collect();
                let at = at.unwrap_or(keys.len()).min(keys.len());
                let tail: Vec<_> = keys[at..]
                    .iter()
                    .filter_map(|k| t.remove_entry(k))
                    .collect();
                let mut value = value.decorated(" ", "");
                if tail.is_empty()
                    && let Some((_, before)) = t.iter_mut().last()
                {
                    // Appended: it takes over the spacing before `}`.
                    let suffix = before.decor().suffix().cloned().unwrap_or_default();
                    before.decor_mut().set_suffix("");
                    value.decor_mut().set_suffix(suffix);
                } else if tail.is_empty() {
                    value.decor_mut().set_suffix(" ");
                }
                let new = toml_edit::Key::new(key).with_leaf_decor(toml_edit::Decor::new(" ", " "));
                t.insert_formatted(&new, value);
                for (key, value) in tail {
                    t.insert_formatted(&key, value);
                }
            }
        }
    }
}

impl<'a> Tab<'a> {
    /// The table at `key`, made one when `create`: a missing key becomes an
    /// empty inline table, a template name (`slot = "lib.voice"`) its table
    /// form (`{ from = "lib.voice" }`).
    pub(super) fn into_child(mut self, key: &str, create: bool) -> Option<Tab<'a>> {
        let is_str = self.get(key).and_then(TomlItem::as_str).map(str::to_owned);
        if let Some(from) = is_str {
            if !create || key != "slot" {
                return None;
            }
            let mut table = InlineTable::new();
            table.insert("from", Value::from(from));
            self.write(key, Some(Value::InlineTable(table)), None);
        } else if self.get(key).is_none() {
            if !create {
                return None;
            }
            self.write(key, Some(Value::InlineTable(InlineTable::new())), None);
        }
        let item = match self {
            Tab::Std(t) => t.get_mut(key)?,
            Tab::Inl(t) => toml_edit::TableLike::get_mut(t, key)?,
        };
        match item {
            TomlItem::Table(t) => Some(Tab::Std(t)),
            TomlItem::Value(Value::InlineTable(t)) => Some(Tab::Inl(t)),
            _ => None,
        }
    }
}

/// The entry of instance `name` in `doc`'s `[instances]`.
pub(in crate::patch) fn entry<'d>(doc: &'d mut DocumentMut, name: &str) -> Option<Tab<'d>> {
    let instances = doc.get_mut("instances")?;
    let item = match instances {
        TomlItem::Table(t) => t.get_mut(name)?,
        TomlItem::Value(Value::InlineTable(t)) => toml_edit::TableLike::get_mut(t, name)?,
        _ => return None,
    };
    match item {
        TomlItem::Table(t) => Some(Tab::Std(t)),
        TomlItem::Value(Value::InlineTable(t)) => Some(Tab::Inl(t)),
        _ => None,
    }
}

/// `text` (a level's file) with slot `slot` unloaded as `slot.unload`
/// writes it: its `load` and `seed` removed, every other byte kept. `None`
/// when the file does not parse or has no such entry. What a Replace's
/// first swap plays (ADR 0037 §6, `live.rs`).
pub(crate) fn unloaded_text(text: &str, slot: &str) -> Option<String> {
    let mut doc: DocumentMut = text.parse().ok()?;
    let mut tab = entry(&mut doc, slot)?;
    tab.write("load", None, None);
    tab.write("seed", None, None);
    Some(doc.to_string())
}

/// Applies `change` to slot `slot`'s entry in `doc`; returns its inverse,
/// preceded by the removals of the tables it had to make (outermost first),
/// so that the inverse list, applied in reverse, leaves none behind.
pub(super) fn apply_change(
    doc: &mut DocumentMut,
    slot: &str,
    change: &Change,
) -> Result<Vec<Change>, PatchError> {
    let tab = entry(doc, slot).ok_or_else(|| {
        refused(
            "unknown-instance",
            format!("no instance `{slot}` at this level"),
        )
    })?;
    apply_change_in(tab, change)
}

/// Applies `change` (its path relative to `tab`) in `tab`; returns its
/// inverse as [`apply_change`] does.
pub(in crate::patch) fn apply_change_in(
    mut tab: Tab<'_>,
    change: &Change,
) -> Result<Vec<Change>, PatchError> {
    let (last, parents) = change
        .path
        .split_last()
        .ok_or_else(|| bad("a change names no key"))?;
    let value = change.value.as_deref().map(parse_value).transpose()?;
    if let Some(decor) = &change.decor
        && !decor_ok(decor)
    {
        return Err(bad(
            "a change's `decor` is spacing and comments only: [key prefix, key suffix, value prefix, value suffix]",
        ));
    }
    // Parents are made only for a value written; a removal under a missing
    // table is already done.
    let mut inverse = Vec::new();
    for (depth, key) in parents.iter().enumerate() {
        let exists = tab.get(key).is_some_and(|i| i.as_str().is_none());
        if !exists && value.is_none() {
            expected(change, None)?;
            return Ok(vec![Change {
                was: None,
                ..change.clone()
            }]);
        }
        if tab.get(key).is_none() {
            inverse.push(Change {
                path: change.path[..=depth].to_vec(),
                value: None,
                at: None,
                decor: None,
                was: None,
            });
        }
        tab = tab
            .into_child(key, value.is_some())
            .ok_or_else(|| bad(format!("`{}` is not a table", change.path.join("."))))?;
    }
    let (old, at) = tab.read(last);
    expected(change, old.as_deref())?;
    let decor = tab.decor(last);
    tab.write_decorated(last, value, change.at, change.decor.as_deref());
    let (now, _) = tab.read(last);
    inverse.push(Change {
        path: change.path.clone(),
        value: old,
        at,
        decor,
        was: Some(now),
    });
    Ok(inverse)
}

/// Whether `decor` ([`Change::decor`], untrusted) is a key line's spacing
/// and comments only: the prefix whole lines, each blank or a `#` comment;
/// the key's suffix and the value's prefix spaces and tabs; the value's
/// suffix spaces and tabs, then at most a `#` comment, on the line.
fn decor_ok(decor: &[String]) -> bool {
    let plain = |c: char| c == ' ' || c == '\t';
    let comment = |text: &str| text.chars().all(|c| c == '\t' || !c.is_control());
    let [prefix, key_suffix, value_prefix, value_suffix] = decor else {
        return false;
    };
    let prefix_ok = prefix.split('\n').all(|line| {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let rest = line.trim_start_matches(plain);
        rest.is_empty() || (rest.starts_with('#') && comment(rest))
    });
    let suffix_ok = {
        let rest = value_suffix.trim_start_matches(plain);
        rest.is_empty() || (rest.starts_with('#') && comment(rest))
    };
    prefix_ok && key_suffix.chars().all(plain) && value_prefix.chars().all(plain) && suffix_ok
}

/// `doc`'s text without instance `name`'s entry: what an edit of that entry
/// alone leaves unchanged.
pub(super) fn without_entry(mut doc: DocumentMut, name: &str) -> String {
    match doc.get_mut("instances") {
        Some(TomlItem::Table(t)) => {
            t.remove(name);
        }
        Some(TomlItem::Value(Value::InlineTable(t))) => {
            t.remove(name);
        }
        _ => {}
    }
    doc.to_string()
}
