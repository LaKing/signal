//! Slots (ADR 0037): an instance with its own interface and optional
//! content, resolved here, before the graph sees it, into an ordinary
//! instance of the content (or nothing, when the slot is empty) with the
//! host's wires renamed to the content's matched ports.
//!
//! - [`Interface`]: a resolved interface, its ports and parameters with
//!   their types; [`parse_interface`] reads an `interfaces/<name>.toml`
//!   template, [`resolve`] a slot's `slot` key (a template, then `remove`,
//!   then the inline entries).
//! - [`SlotResolution`]: what the plan build decided for one slot (the match
//!   table, the dropped wires, the unheard outputs), for `describe` and the
//!   UI; the plan itself carries no record of it.
//!
//! The matching rule is exact names plus `map` (ADR 0037 §4); everything
//! about it is decided by the two texts alone.
//!
//! ADR 0045: an **auto** port (`{}`, or `auto = true`) takes the fields it
//! does not pin from its defining end, resolved per level in five stages
//! (`Level::infer`) before the checks; nothing of it reaches the plan.

use serde::Serialize;
use signal_core::{PortKind, PortShape};

mod catalogue;
mod contents;
mod definition;
mod generate;
mod interface;
mod types;

pub use catalogue::{
    ContentNames, ContentPort, LibraryInterface, content_names, interface_templates,
    library_interfaces, library_template, project_content,
};
use interface::shape_json;
pub use interface::{Auto, AutoEnd, AutoFrom, Field, Interface, InterfacePort, Role, Voice};
pub(crate) use interface::{FIELDS, Problem, kind_name, kind_of, parse_interface, resolve};
pub use types::retyped;

/// The prefix of a library template reference (`lib.deck`).
pub(crate) const LIBRARY_TEMPLATE: &str = "lib.";

/// ADR 0044 §9: the most voices a slot may have, `std.voice_alloc`'s width.
pub(crate) const MAX_VOICES: u32 = 64;

/// ADR 0044 §4–5: the generated composite's allocator, unpack and sum types.
const ALLOCATOR: &str = "std.voice_alloc";

const UNPACK: &str = "std.unpack64";

/// A poly slot's voices' rest length *R* (ADR 0044 §11): 1024 frames,
/// 21.3 ms at 48 kHz.
const SLEEP_REST: u64 = 1024;

const PACK: &str = "std.pack64";

const REDUCE: &str = "std.reduce64";

/// ADR 0044 §2: the allocator's outputs an `each` input may name.
const ALLOCATED: [&str; 3] = ["hz", "gate", "velocity"];

/// One row of a slot's match table.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Match {
    /// The slot's port or parameter.
    pub port: String,
    /// Input, output or parameter.
    pub role: Role,
    /// The content's port or parameter it matched, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// Why it is unmatched, if it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What the plan build decided for one slot (ADR 0037 §5): the UI's side
/// table. The plan carries no record of it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SlotResolution {
    /// The slot's address in the written structure: `/deck_a`, or
    /// `<composite>/<instance>` for a slot inside a project composite.
    pub slot: String,
    /// Its resolved interface.
    pub interface: Interface,
    /// Its `load`, as written; `None` for an empty slot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load: Option<String>,
    /// The match table, one row per interface port and parameter (empty
    /// for an empty slot).
    pub matches: Vec<Match>,
    /// The host's wires the plan leaves out, `from -> to` as written.
    pub dropped: Vec<String>,
    /// The content's outputs not in the interface: computed, heard
    /// nowhere.
    pub unheard: Vec<String>,
    /// ADR 0044 §5: a polyphonic slot's voices; `None` for a slot without
    /// `voices`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voices: Option<SlotVoices>,
}

/// A polyphonic slot's voices, as the side table records them (ADR 0044
/// §5).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SlotVoices {
    /// How many.
    pub count: u32,
    /// The allocator's legato.
    pub legato: bool,
    /// Whether its voices sleep while silent (ADR 0044 §11).
    pub sleep: bool,
    /// The generated definition its instance is of (`poly:/synth` at the root, `poly:rack/synth` in the composite `rack`).
    pub definition: String,
    /// Each voice's address relative to the slot's (`v0`, `v1`, …); empty
    /// for an empty slot.
    pub voices: Vec<String>,
}

/// An auto port's effective type (ADR 0045 §9, `retyped`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PortType {
    /// Its shape.
    #[serde(serialize_with = "shape_json")]
    pub shape: PortShape,
    /// Its rate divisor.
    pub rate: u32,
    /// Its kind.
    pub kind: PortKind,
    /// Its unit.
    pub unit: Option<String>,
    /// Its range.
    pub range: Option<(f64, f64)>,
}

/// An auto port whose inferred type an edit changed (ADR 0045 phase 2,
/// `retyped` on `reload` and in the `patch` reply).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Retyped {
    /// The slot, as [`SlotResolution::slot`] names it.
    pub slot: String,
    /// The port.
    pub port: String,
    /// Its type before the edit.
    pub before: PortType,
    /// Its type after it.
    pub after: PortType,
}

/// A slot of a project's own files: the definition naming it (`""`: the
/// project root) and its instance name.
pub(crate) type SlotKey = (String, String);
