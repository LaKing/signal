//! The slot ops of `patch` (ADR 0037 §2, §7, phase 3): a slot added, its
//! content loaded, replaced or unloaded, its `map` written, its interface
//! edited (ports and parameters added, removed, renamed, retyped; detached
//! from its template or set to one). Each writes only the slot's entry in
//! the level's file (and, for a rename, the level's wires and exports that
//! name the port), key by key with `toml_edit`, so everything else in the
//! text stays as it was: comments, order, formatting.
//!
//! The inverse of an entry edit is `slot.restore`: the keys it changed,
//! each with its old value as written (TOML text) and its old place in its
//! table, and the wires to rename back. An undo puts back what the keys
//! said, byte for byte for the values; a key that a section held
//! (`[instances.x.slot]`) comes back inline. Untrusted, it may touch only
//! the slot's own keys (`slot`, `load`, `map`, `set`, `seed` and its
//! interface parameters' values) and the wires on the slot's ports, and the
//! load that follows checks what it wrote.

use serde::{Deserialize, Serialize};

use super::{PatchError, refused};
use crate::slot::Role;

mod edit;
mod read;
mod table;
mod write;

pub(super) use edit::SlotEdit;
pub(crate) use read::json_text;
pub(super) use read::{is_slot, read_slot};
pub(crate) use table::unloaded_text;
pub(super) use table::{Tab, apply_change_in, entry, item_text};

pub(super) use write::slot_entry;

/// One key a slot op changed, relative to the slot's entry: its `path`
/// (`["slot", "inputs", "in"]`, `["load"]`), its value as written (TOML
/// text; `None`: absent) and its place among its table's keys.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// The keys from the entry down.
    pub path: Vec<String>,
    /// The value, as TOML text; `None` removes the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Its place among its table's keys (`None`: appended).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<usize>,
    /// In a section (`[instances.x]`), the key's line as written around
    /// the key and the value: `[key prefix, key suffix, value prefix, value
    /// suffix]` (the comment lines above it, its trailing comment), so an
    /// undo puts them back; absent in an inline table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decor: Option<Vec<String>>,
    /// The precondition (external review, 2026-10-31): the value the key
    /// must hold for the change to apply, as TOML text (`null`: the key
    /// must be absent; not given: none). The server puts it in every change
    /// of an inverse it writes (the value the change it undoes left), so an
    /// undo of a slot or export op whose key another client changed since
    /// is refused as `changed`, never overwriting the newer edit.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub was: Option<Option<String>>,
}

/// A field that may be `null` (`Some(None)`) or absent (`None`, the default).
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

/// Whether two values as TOML text (`None`: absent) are the same value.
fn same_value(a: Option<&str>, b: Option<&str>) -> bool {
    let read = |text: &str| {
        format!("v = {text}\n")
            .parse::<toml::Table>()
            .ok()
            .and_then(|mut t| t.remove("v"))
    };
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a == b || matches!((read(a), read(b)), (Some(x), Some(y)) if x == y),
        _ => false,
    }
}

/// `change`'s precondition against `now`, the key's value as it is.
fn expected(change: &Change, now: Option<&str>) -> Result<(), PatchError> {
    let Some(was) = &change.was else {
        return Ok(());
    };
    if same_value(was.as_deref(), now) {
        return Ok(());
    }
    let say = |v: Option<&str>| v.map_or_else(|| "absent".to_owned(), |v| format!("`{v}`"));
    Err(refused(
        "changed",
        format!(
            "not undone: `{}` changed elsewhere since this change was made (it is {} now, not {}); the newer edit is kept",
            change.path.join("."),
            say(now),
            say(was.as_deref())
        ),
    ))
}

/// A port or parameter as `slot.interface` names it (ADR 0037 §3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortJson {
    /// Its name.
    pub name: String,
    /// `input`, `output` or `parameter`; for a retype, absent keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// `"signal"` (default), `"events"` or `{"vector": N}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<serde_json::Value>,
    /// A rate divisor, default 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<u32>,
    /// A port kind, default `generic`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Presentation only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Presentation only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<[f64; 2]>,
    /// Presentation only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// ADR 0045 §9, an `add`: an auto port, typed by its connections; the
    /// fields given here are pinned. Without it an `add` is a typed port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
    /// ADR 0045 §9, a `retype`: these fields (`shape`, `rate`, `kind`,
    /// `unit`, `range`) become inferred. A typed port becomes auto, every
    /// other field pinned at its effective value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpin: Option<Vec<String>>,
}

impl<'de> Deserialize<'de> for Role {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Role, D::Error> {
        match String::deserialize(deserializer)?.as_str() {
            "input" | "in" => Ok(Role::Input),
            "output" | "out" => Ok(Role::Output),
            "parameter" => Ok(Role::Parameter),
            other => Err(serde::de::Error::custom(format!(
                "unknown role `{other}`; roles: input, output, parameter"
            ))),
        }
    }
}

/// The keys of an instance entry a slot op may write: the slot's own, and
/// any other plain name (an interface parameter's value).
fn writable(first: &str) -> bool {
    match first {
        "slot" | "load" | "map" | "set" | "seed" | "snapshot_exclude" => true,
        "module" | "project" | "gpu" | "pattern" => false,
        name => super::valid_name(name),
    }
}

/// The table of a role in a slot's interface.
fn role_key(role: Role) -> &'static str {
    match role {
        Role::Input => "inputs",
        Role::Output => "outputs",
        Role::Parameter => "parameters",
    }
}
