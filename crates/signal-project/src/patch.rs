//! Patching from the schematic (ADR 0026 §6, M2.9-3, `docs/ui-protocol.md`
//! "patch"): the five ops written into a level's file (`project.toml` or
//! `composites/<name>.toml`) and positions into `ui/schematic.toml`, as text.
//! Control-thread code: it works on text, the caller reads and writes files.
//!
//! Every change is a list of edits, each anchored to an item edge (an entry,
//! a table header, the connections array's `[`, the file start) plus a byte
//! offset into the gap after it. An entry is an instance (by name) or a
//! connection (by index). `commit` rewrites the inside of instance entries
//! only, never a gap, so an anchor survives a commit between a patch and its
//! undo. Applying an edit returns its exact inverse, and a patch's inverse is
//! the reversed list of them: an undo restores the bytes the forward op
//! changed, whatever they were (a comma, a created `[wiring]`). The files are
//! located with `toml_edit`'s parsed spans and spliced as whole lines, so a
//! removed line takes its own trailing comment and never a neighbour's.
//!
//! An op that carries edits (an inverse the page sends back) is untrusted:
//! the edits must pass the gap checks, and the change they make must be
//! exactly what a forward op makes, in one direction or the other, compared
//! as whole texts byte for byte.

use std::collections::BTreeMap;
use std::fmt;

use crate::slot::{ContentNames, Interface};

mod entries;
mod group;
mod inside;
mod make;
mod ops;
mod plan;
mod replay;
mod slot;
mod text;

pub use group::{part_key, part_path};
pub use inside::FileChange;
pub(crate) use slot::unloaded_text;
pub use slot::{Change, PortJson};

pub use ops::{Edit, Item, Layout, Op, Pos};
use plan::{Patching, valid_name, written};
#[cfg(test)]
use replay::run_checked;
use text::{Scheme, map};
#[cfg(test)]
use text::{anchor, positions_scheme};

/// Why a patch was refused: a `docs/ui-protocol.md` error code and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchError {
    /// `bad-value`, `unknown-instance`, `unknown-module`, `does-not-load` or
    /// `write-failed`.
    pub code: &'static str,
    /// Why.
    pub message: String,
}

impl fmt::Display for PatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

fn refused(code: &'static str, message: impl Into<String>) -> PatchError {
    PatchError {
        code,
        message: message.into(),
    }
}

fn bad(message: impl Into<String>) -> PatchError {
    refused("bad-value", message)
}

/// What a patch is applied with.
pub struct Context<'a> {
    /// The level: `""` the top level, else a composite's name.
    pub level: &'a str,
    /// A module type's parameters in declared order (a composite's exported
    /// ones), `None` for a module the project does not know.
    pub module: &'a dyn Fn(&str) -> Option<Vec<String>>,
    /// ADR 0037: the project's interface templates by name
    /// (`interfaces/<name>.toml`; the library's are known here).
    pub templates: &'a BTreeMap<String, Interface>,
    /// ADR 0037 §7: what a slot's content (`load`, as written) offers,
    /// `None` when it does not resolve: a Replace then keeps every `map` and
    /// `set` entry, and the load check judges them.
    pub content: &'a dyn Fn(&str) -> Option<ContentNames>,
    /// ADR 0037, editable insides: the project's file at `path`
    /// (`composites/<name>.toml`) as it is now, `None` when absent.
    pub file: &'a dyn Fn(&str) -> Option<String>,
    /// What a slot's content (`load`, as written) is copied from
    /// ([`crate::inside::source`]); `None` for a project or an unknown name.
    pub source: &'a dyn Fn(&str) -> Option<crate::inside::Source>,
    /// ADR 0046 §8: the ports and parameters of the level's instance
    /// `name` that the project's panels bind (`/name.<port>` at the top
    /// level, through every instance path of a composite level), by name:
    /// `slot.group` puts them into the interface. The caller's (the panels
    /// are `ui/`'s); empty when it knows none.
    pub bound: &'a dyn Fn(&str) -> Vec<String>,
}

/// ADR 0046 §7: the names of slot `slot`'s resolved interface (its ports'
/// and parameters') in a level's text, with the project's `templates`;
/// `None` when the entry is no slot (or does not read).
pub fn interface_names(
    text: &str,
    slot: &str,
    templates: &BTreeMap<String, Interface>,
) -> Option<Vec<String>> {
    slot::read_slot(text, slot, templates).ok().map(|read| {
        read.interface
            .ports
            .iter()
            .map(|p| p.name.clone())
            .collect()
    })
}

/// A [`Context::bound`] that knows no panel binding.
pub fn no_bindings(_: &str) -> Vec<String> {
    Vec::new()
}

/// A patch applied: the level's new text, `ui/schematic.toml`'s (`None`:
/// absent), whether that changed, and the inverse ops.
#[derive(Debug)]
pub struct Patched {
    /// The level file.
    pub text: String,
    /// `ui/schematic.toml`; `None` when it is absent or removed.
    pub positions: Option<String>,
    /// Whether `ui/schematic.toml` changed.
    pub positions_changed: bool,
    /// The ops that undo the patch, in order.
    pub inverse: Vec<Op>,
    /// What a slot op says it did besides (a Replace's removed `map` and
    /// `set` entries).
    pub notes: Vec<String>,
    /// ADR 0037 §2: the slot ports renamed, `slot.old` → `slot.new` at the
    /// level, in order: the caller rewrites the panel bindings on them.
    pub renamed: Vec<(String, String)>,
    /// ADR 0051 §5 (`slot.make`): each moved instance's port or parameter
    /// that is now a port of the new slot, `inst.port` → `slot.port`: the
    /// caller rebinds the panels on them.
    pub made: Vec<(String, String)>,
    /// ADR 0037 §2, ADR 0041: the slot ports renamed (`slot.old`,
    /// `Some(slot.new)`) and removed (`slot.port`, `None`) at the level, in
    /// the order the ops did them (an op's removals before its renames): the
    /// caller moves or drops their snapshots' values in that order.
    pub follow: Vec<(String, Option<String>)>,
    /// ADR 0037, editable insides: the other files the patch writes (a
    /// slot's own inside made, removed, or its exports kept in step with
    /// the slot's interface), each with its text before and after.
    pub files: Vec<FileChange>,
}

/// Applies `ops` in order to `text` (the level file) and `positions`
/// (`ui/schematic.toml`, `None` when absent). Nothing is written; the whole
/// patch fails together.
pub fn apply(
    text: &str,
    positions: Option<&str>,
    ops: &[Op],
    ctx: &Context<'_>,
) -> Result<Patched, PatchError> {
    let mut patch = Patching {
        text: text.to_owned(),
        positions: positions.map(str::to_owned),
        positions_changed: false,
        ctx,
        notes: Vec::new(),
        renamed: Vec::new(),
        made: Vec::new(),
        follow: Vec::new(),
        files: BTreeMap::new(),
    };
    map(&patch.text, &Scheme::LEVEL).map_err(|e| refused("does-not-load", e))?;
    let mut inverse = Vec::new();
    for op in ops {
        inverse.extend(patch.op(op)?);
    }
    inverse.reverse();
    Ok(Patched {
        text: patch.text,
        positions: patch.positions,
        positions_changed: patch.positions_changed,
        inverse,
        notes: patch.notes,
        renamed: patch.renamed,
        made: patch.made,
        follow: patch.follow,
        files: inside::changed(patch.files),
    })
}

/// ADR 0037 §7: the contents `ops` would write into slots' `load`
/// (`slot.add`, `slot.load`, a `slot.restore` of `load`), as written.
pub fn loads_of(ops: &[Op]) -> Vec<String> {
    let mut loads = Vec::new();
    for op in ops {
        match op {
            Op::SlotAdd {
                load: Some(load), ..
            }
            | Op::SlotLoad { load, .. } => loads.push(load.clone()),
            Op::SlotRestore { changes, .. } => {
                for change in changes.iter().filter(|c| c.path == ["load"]) {
                    let read = change.value.as_deref().and_then(|text| {
                        toml::from_str::<toml::Table>(&format!("v = {text}")).ok()
                    });
                    if let Some(load) = read.as_ref().and_then(|t| t.get("v")?.as_str()) {
                        loads.push(load.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    loads
}

/// ADR 0037 §7: the projects the instances of `text` (a `project.toml` or a
/// composite's file) include (`project = "…"`) or load into slots (`load`
/// of an entry with `slot`, when it is a project path), as written.
pub fn projects_in(text: &str) -> Vec<String> {
    let Ok(table) = toml::from_str::<toml::Table>(text) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let entries = table.get("instances").and_then(toml::Value::as_table);
    for entry in entries.into_iter().flat_map(|t| t.values()) {
        let Some(entry) = entry.as_table() else {
            continue;
        };
        if let Some(project) = entry.get("project").and_then(toml::Value::as_str) {
            found.push(project.to_owned());
        }
        if entry.get("slot").is_some()
            && let Some(load) = entry.get("load").and_then(toml::Value::as_str)
            && crate::is_project_path(load)
        {
            found.push(load.to_owned());
        }
    }
    found
}

/// The instance names `ops` remove.
pub fn removed_instances(ops: &[Op]) -> Vec<&str> {
    ops.iter()
        .filter_map(|op| match op {
            Op::InstanceRemove { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod slot_tests;

#[cfg(test)]
mod inside_tests;

#[cfg(test)]
mod group_tests;

#[cfg(test)]
mod make_tests;
