//! What a client asks ([`Op`]) and the edits it becomes ([`Edit`]).

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{Change, PortJson};

/// One patch op (`docs/ui-protocol.md` "patch"). `edits` and `layout` are
/// inverse-only: the server writes them into `inverse`, the page sends them
/// back unchanged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum Op {
    /// An instance, appended to `[instances]`, at `x`, `y` in the schematic.
    #[serde(rename = "instance.add")]
    InstanceAdd {
        /// Its name at the level.
        name: String,
        /// Its module: a registry type or a project composite.
        module: String,
        /// Parameter values.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        params: BTreeMap<String, f64>,
        /// Its schematic position.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<f64>,
        /// Its schematic position.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<f64>,
        /// Inverse-only: the level file's edits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edits: Option<Vec<Edit>>,
        /// Inverse-only: `ui/schematic.toml`'s edits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layout: Option<Layout>,
    },
    /// An instance, with its connections at the level and its position.
    #[serde(rename = "instance.remove")]
    InstanceRemove {
        /// Its name at the level.
        name: String,
        /// Inverse-only: the level file's edits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edits: Option<Vec<Edit>>,
        /// Inverse-only: `ui/schematic.toml`'s edits.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layout: Option<Layout>,
    },
    /// A connection, appended to `connections`.
    #[serde(rename = "connection.add")]
    ConnectionAdd {
        /// `instance.port`.
        from: String,
        /// `instance.port`.
        to: String,
        /// Its factor; 1 when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scale: Option<f64>,
        /// Inverse-only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edits: Option<Vec<Edit>>,
    },
    /// The first connection `from` → `to` in source order.
    #[serde(rename = "connection.remove")]
    ConnectionRemove {
        /// `instance.port`.
        from: String,
        /// `instance.port`.
        to: String,
        /// Inverse-only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edits: Option<Vec<Edit>>,
    },
    /// The first connection `from` → `to`'s factor; 1 removes the key.
    #[serde(rename = "connection.scale")]
    ConnectionScale {
        /// `instance.port`.
        from: String,
        /// `instance.port`.
        to: String,
        /// The factor.
        scale: f64,
        /// Inverse-only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        edits: Option<Vec<Edit>>,
    },
    /// ADR 0037: a slot, appended to `[instances]` as `instance.add` appends
    /// an instance: `name = { slot = <slot>, load = "<load>" }`.
    #[serde(rename = "slot.add")]
    SlotAdd {
        /// Its name at the level.
        name: String,
        /// Its interface: a template's name (`"lib.voice"`, `"deck"`) or a
        /// table (`{"inputs": {"in": "audio"}}`); absent: `{}`.
        #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
        slot: serde_json::Value,
        /// Its content, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        load: Option<String>,
        /// Its schematic position.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<f64>,
        /// Its schematic position.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<f64>,
    },
    /// ADR 0038 §3 (M4.1): a device slot, appended to `[instances]` as
    /// `instance.add` appends an instance: `name = { device = { play =
    /// "<play>", role = "<role>" } }`. The project names a layout and a
    /// role, never hardware; the machine binds the role (`device.route`).
    #[serde(rename = "device.add")]
    DeviceAdd {
        /// Its name at the level (the top level only).
        name: String,
        /// Its play side's layout (`stereo`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        play: Option<String>,
        /// Its capture side's layout (`mono`, `stereo`; ADR 0038 §7);
        /// exactly one of `play` and `capture`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capture: Option<String>,
        /// Its role.
        role: String,
        /// Its schematic position.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<f64>,
        /// Its schematic position.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<f64>,
    },
    /// ADR 0037 §6–7: `load` written (a Load, or a Replace of the content
    /// loaded): `map` and `set` replace the slot's when given, else the
    /// entries the new content accepts are kept and the rest removed.
    #[serde(rename = "slot.load")]
    SlotLoad {
        /// The slot's name at the level.
        slot: String,
        /// The content: a module reference or a project path.
        load: String,
        /// The slot's new `map` (`{}` removes it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        map: Option<BTreeMap<String, serde_json::Value>>,
        /// The slot's new `set` (`{}` removes it).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        set: Option<BTreeMap<String, f64>>,
    },
    /// ADR 0037 §6: `load` removed (and `seed`, a project's): the slot empty.
    #[serde(rename = "slot.unload")]
    SlotUnload {
        /// The slot's name at the level.
        slot: String,
    },
    /// ADR 0044 §7: the slot's `voices` written: a count from 1 to 64,
    /// `{count, legato}`, or `null` (removed: the slot mono again).
    #[serde(rename = "slot.voices")]
    SlotVoices {
        /// The slot's name at the level.
        slot: String,
        /// The new value.
        voices: serde_json::Value,
    },
    /// ADR 0037 §4: the slot's `map` written (`{}` removes it).
    #[serde(rename = "slot.map")]
    SlotMap {
        /// The slot's name at the level.
        slot: String,
        /// Slot port or parameter → the content's name, or `false`.
        map: BTreeMap<String, serde_json::Value>,
    },
    /// ADR 0037 §2: the slot's interface edited.
    #[serde(rename = "slot.interface")]
    SlotInterface {
        /// The slot's name at the level.
        slot: String,
        /// Ports and parameters added.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        add: Vec<PortJson>,
        /// Removed (a template's: named in `remove`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        remove: Vec<String>,
        /// Renamed, old → new, with the level's wires and exports on them.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        rename: BTreeMap<String, String>,
        /// Declared anew (shape, rate, kind, unit, range, group).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        retype: Vec<PortJson>,
        /// Remove the wires on removed ports too (else refused, `in-use`).
        #[serde(
            default,
            rename = "removeWires",
            skip_serializing_if = "std::ops::Not::not"
        )]
        remove_wires: bool,
        /// ADR 0046 §7: remove the controls of the slot's part on removed
        /// ports too (else refused, `in-use`). The host's: the part is a
        /// panel file.
        #[serde(
            default,
            rename = "removeControls",
            skip_serializing_if = "std::ops::Not::not"
        )]
        remove_controls: bool,
        /// "Detach from template": the resolved interface written inline.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        detach: bool,
        /// The interface set to this template alone (`slot = "<template>"`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        template: Option<String>,
    },
    /// The inverse of a slot op: keys of the slot's entry set back to what
    /// they said, and the level's wires on its ports renamed back.
    #[serde(rename = "slot.restore")]
    SlotRestore {
        /// The slot's name at the level.
        slot: String,
        /// The keys, in order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        changes: Vec<Change>,
        /// Port → port, the wires and exports renamed.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        wires: BTreeMap<String, String>,
    },
    /// ADR 0037, editable insides: the slot's own inside made, a project
    /// composite `composites/<name>.toml` copied from its content (empty,
    /// a project or library composite, a primitive wrapped) with
    /// `inside_of` naming the slot and its exports named after the slot's
    /// ports; the slot then loads it (its `map` removed).
    #[serde(rename = "slot.inside")]
    SlotInside {
        /// The slot's name at the level.
        slot: String,
        /// The new composite's name (absent: `<slot>_inside`, or
        /// `<level>_<slot>_inside`, then `_2`, `_3`, … while taken).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// A slot's own inside's file (`composites/<name>.toml`, whose text
    /// has `inside_of`) set to `text` (absent: removed) while it holds
    /// `was` (absent: it does not exist): the inverse of `slot.inside` and
    /// of an interface edit that keeps the inside's exports in step.
    #[serde(rename = "composite.file")]
    CompositeFile {
        /// The composite's name.
        name: String,
        /// Its new text; absent removes the file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// Its text now; absent: it does not exist.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        was: Option<String>,
    },
    /// ADR 0037, editable insides: an inner port added to the composite
    /// level's export `name` of `role` (a frame pin wired inside): an
    /// input's or a parameter's targets gain `port`, an output is `port`.
    #[serde(rename = "export.connect")]
    ExportConnect {
        /// `input`, `output` or `parameter`.
        role: crate::slot::Role,
        /// The export's name.
        name: String,
        /// `instance.port` at the level.
        port: String,
    },
    /// The inner port `port` taken from the composite level's export
    /// `name` of `role`; the export goes with its last port.
    #[serde(rename = "export.disconnect")]
    ExportDisconnect {
        /// `input`, `output` or `parameter`.
        role: crate::slot::Role,
        /// The export's name.
        name: String,
        /// `instance.port` at the level.
        port: String,
    },
    /// ADR 0046 §8 (phase 2): the slot made the plain instance of what it
    /// loads again, the reverse of `slot.group`; its part's controls go
    /// back into the host's panel (the host's side).
    #[serde(rename = "slot.ungroup")]
    SlotUngroup {
        /// The slot.
        slot: String,
    },
    /// ADR 0046 §8: an instance made a slot holding what it was, with the
    /// same names: `module = "x"` becomes `slot = { … }, load = "x"`
    /// (`project = "…"` becomes `load = "…"`, `seed` and `set` kept), its
    /// interface every port a wire, an export or a host binding at the
    /// level names (auto, `{}`) and every parameter the entry sets, a wire
    /// reaches, an export names or a binding names. The plan does not
    /// change. The host also moves the panel controls on the instance into
    /// the slot's part (`controls`: their indexes among `ui/main.html`'s
    /// controls; absent: all).
    #[serde(rename = "slot.group")]
    SlotGroup {
        /// The instance's name at the level.
        instance: String,
        /// The host's: which of the main panel's controls on the instance
        /// move into the part.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        controls: Option<Vec<usize>>,
    },
    /// ADR 0051 §5: Make instrument, `slot.group` extended to several
    /// instances of the top level: they move into slot `slot`'s new own
    /// inside with the connections among them, every connection across
    /// its boundary through a port of its interface, the slot written with
    /// `seed = "run"` so their random streams are kept. The host moves the
    /// panel controls on them into the slot's part.
    #[serde(rename = "slot.make")]
    SlotMake {
        /// The new slot's name.
        slot: String,
        /// The instances it takes, in the order given.
        instances: Vec<String>,
    },
    /// The level's text set to `text` while it is `was`, byte for byte:
    /// the inverse of `slot.make`.
    #[serde(rename = "level.restore")]
    LevelRestore {
        /// The text to set.
        text: String,
        /// The text it must be now.
        was: String,
    },
    /// ADR 0046 §8: a presentation file under `ui/` (`main.html`,
    /// `windows.toml` or `parts/<key>.html`, named relative to `ui/`) set
    /// to `text` (absent: removed) while it holds `was` (absent: it does
    /// not exist): the inverse of `slot.group`'s panel move and of a
    /// slot's part removed with it.
    #[serde(rename = "panel.restore")]
    PanelRestore {
        /// The file, relative to `ui/`.
        file: String,
        /// Its new text; absent removes the file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// Its text now; absent: it does not exist.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        was: Option<String>,
    },
    /// The inverse of an export op: keys of the level's `[exports]` set
    /// back to what they said (`path` from the file's root:
    /// `["exports", "<role table>", "<name>"]`, or `["exports"]`, the
    /// table itself, made or removed empty).
    #[serde(rename = "export.restore")]
    ExportRestore {
        /// The keys, in order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        changes: Vec<Change>,
    },
}

/// `ui/schematic.toml`'s edits of an op; `created`: the file is removed when
/// the edits leave it empty.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// The edits.
    pub edits: Vec<Edit>,
    /// Remove the file when it is then empty.
    #[serde(default)]
    pub created: bool,
}

/// One text edit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "lowercase")]
pub enum Edit {
    /// Inserts `text` at `at`.
    Insert {
        /// Where.
        at: Pos,
        /// What.
        text: String,
    },
    /// Deletes exactly `text` at `at`.
    Delete {
        /// Where.
        at: Pos,
        /// What.
        text: String,
    },
    /// Removes the entry `item`, with exactly `before` and `after` around
    /// it; with `entry`, only while the entry is still what it says.
    Cut {
        /// The entry.
        item: Item,
        /// The bytes just before it.
        before: String,
        /// The bytes just after it.
        after: String,
        /// The precondition (external review, 2026-10-31): the entry as the
        /// change that wrote it left it, which the server puts in every cut
        /// of an inverse. A connection must still be exactly this text; an
        /// instance must still say the same but for its numbers (a
        /// parameter committed meanwhile is kept, never a conflict). An
        /// entry changed otherwise is refused as `changed`: an undo never
        /// overwrites another client's newer edit of what it restores.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entry: Option<String>,
    },
}

/// A position: the end of `item` plus `offset` bytes into the gap after it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pos {
    /// The anchor.
    pub item: Item,
    /// Bytes after its end.
    pub offset: usize,
}

/// An anchor: `instance:<name>` (`instance:<name>#<n>`: piece `n` of an
/// instance written as dotted keys among other entries), `connection:<index>`,
/// `table:<path>`, `array` (after the connections array's `[`) or `file`
/// (its start).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    /// An instance entry (or a position entry in `ui/schematic.toml`), and
    /// which piece of it (0 for one written in one place).
    Instance(String, usize),
    /// A connection entry.
    Connection(usize),
    /// A table's header.
    Table(String),
    /// After the connections array's `[`.
    Array,
    /// The file's start.
    File,
}

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Item::Instance(name, 0) => write!(f, "instance:{name}"),
            Item::Instance(name, piece) => write!(f, "instance:{name}#{piece}"),
            Item::Connection(k) => write!(f, "connection:{k}"),
            Item::Table(path) => write!(f, "table:{path}"),
            Item::Array => f.write_str("array"),
            Item::File => f.write_str("file"),
        }
    }
}

impl FromStr for Item {
    type Err = String;

    fn from_str(s: &str) -> Result<Item, String> {
        match s.split_once(':') {
            Some(("instance", name)) => match name.rsplit_once('#') {
                Some((name, piece)) => piece
                    .parse()
                    .map(|piece| Item::Instance(name.to_owned(), piece))
                    .map_err(|_| format!("bad item `{s}`")),
                None => Ok(Item::Instance(name.to_owned(), 0)),
            },
            Some(("connection", k)) => k
                .parse()
                .map(Item::Connection)
                .map_err(|_| format!("bad item `{s}`")),
            Some(("table", path)) => Ok(Item::Table(path.to_owned())),
            None if s == "array" => Ok(Item::Array),
            None if s == "file" => Ok(Item::File),
            _ => Err(format!("bad item `{s}`")),
        }
    }
}

impl Serialize for Item {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Item, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}
