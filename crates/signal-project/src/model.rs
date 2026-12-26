//! The file model: what `project.toml` and `composites/<name>.toml` may
//! contain, as serde structs that keep the source span of everything an error
//! can point at. The JSON Schema is generated from the same structs.
//!
//! Every table refuses unknown keys. Instance tables are open (their keys are
//! parameter names), so the graph checks those keys against the module;
//! `module`, `gpu` (M2.7-2), `pattern` (ADR 0028 §3), `project`, `seed`,
//! `set` (ADR 0035 §1), `slot`, `load` and `map` (ADR 0037 §2) and `device`
//! and `render` (ADR 0038 §3) are reserved there.

use std::collections::BTreeMap;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use toml::Spanned;

mod instances;
mod ports;
mod targets;

pub(crate) use instances::{
    DeviceSpec, InstanceEntry, PlaySpec, SeedKey, VoicesKey, VoicesSpec, voice_count,
};
pub(crate) use ports::{KINDS, MapValue, ParamSpec, PortSpec, ShapeSpec, SlotSpec};
pub(crate) use targets::{OutputTarget, Targets};

/// The instances of a project or composite, by local name.
pub(crate) type Instances = BTreeMap<Spanned<String>, Spanned<InstanceEntry>>;

/// Export tables by export name.
pub(crate) type ExportTargets = BTreeMap<Spanned<String>, Spanned<Targets>>;

/// A Signal project file, `project.toml`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectFile {
    /// The format version of this file; this version of Signal reads 1.
    #[schemars(schema_with = "schema_version")]
    pub(crate) schema_version: Spanned<i64>,
    /// The project's name and run settings.
    pub(crate) project: ProjectSection,
    /// The module instances, by name.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, InstanceEntry>")]
    pub(crate) instances: Option<Spanned<Instances>>,
    /// The connections between instances.
    #[serde(default)]
    pub(crate) wiring: Wiring,
    /// ADR 0035 §2: what the project exposes when another project includes
    /// it (or loads it into a slot). Rendered alone, they mean nothing.
    #[serde(default)]
    pub(crate) exports: ExportsSection,
}

/// A slot interface template, `interfaces/<name>.toml` (ADR 0037 §3): ports
/// and parameters with their types, and nothing inside.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct InterfaceFile {
    /// The format version of this file; this version of Signal reads 1.
    #[schemars(schema_with = "schema_version")]
    pub(crate) schema_version: Spanned<i64>,
    /// The template's name and description.
    pub(crate) interface: InterfaceSection,
    /// Its inputs, by name.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, PortSpec>")]
    pub(crate) inputs: BTreeMap<Spanned<String>, Spanned<PortSpec>>,
    /// Its outputs, by name.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, PortSpec>")]
    pub(crate) outputs: BTreeMap<Spanned<String>, Spanned<PortSpec>>,
    /// Its parameters, by name.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, ParamSpec>")]
    pub(crate) parameters: BTreeMap<Spanned<String>, Spanned<ParamSpec>>,
}

/// `[interface]`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct InterfaceSection {
    /// The template's name: its file name without `.toml`.
    #[schemars(with = "String")]
    pub(crate) name: Spanned<String>,
    /// What the interface is for.
    #[serde(default)]
    pub(crate) description: Option<String>,
}

/// A Signal composite file, `composites/<name>.toml`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompositeFile {
    /// The format version of this file; this version of Signal reads 1.
    #[schemars(schema_with = "schema_version")]
    pub(crate) schema_version: Spanned<i64>,
    /// The composite's name.
    pub(crate) composite: CompositeSection,
    /// The module instances, by name.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, InstanceEntry>")]
    pub(crate) instances: Option<Spanned<Instances>>,
    /// The connections between instances.
    #[serde(default)]
    pub(crate) wiring: Wiring,
    /// What the composite exposes to the instance that uses it.
    #[serde(default)]
    pub(crate) exports: ExportsSection,
}

/// `[project]`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectSection {
    /// The project's name.
    pub(crate) name: String,
    /// The sample rate in frames per second.
    #[serde(default = "default_sample_rate")]
    #[schemars(with = "u32", range(min = 1))]
    pub(crate) sample_rate: Spanned<u32>,
    /// The master seed of every random stream.
    #[serde(default = "default_seed")]
    #[schemars(with = "u64")]
    pub(crate) seed: Spanned<u64>,
}

fn default_sample_rate() -> Spanned<u32> {
    Spanned::new(0..0, 96_000)
}

fn default_seed() -> Spanned<u64> {
    Spanned::new(0..0, 0)
}

/// `[composite]`.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompositeSection {
    /// The composite's name: its file name without `.toml`, used as the module
    /// reference of its instances.
    #[schemars(with = "String")]
    pub(crate) name: Spanned<String>,
    /// The palette group (ADR 0027 §1: `core`, `generator`, `filter`,
    /// `envelope`, `delay`, `physical`, `event`, `visual`, `io`), as a
    /// primitive type's descriptor has one. Required in a library composite.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub(crate) category: Option<Spanned<String>>,
    /// What the composite does and what each export means. Required in a
    /// library composite.
    #[serde(default)]
    pub(crate) description: Option<String>,
    /// ADR 0037, editable insides (2026-10-27): the slot whose own inside
    /// this composite is, `"<slot>"` at the top level or
    /// `"<composite>/<slot>"` in a composite. Presentation and ownership
    /// only: the plan never reads it.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub(crate) inside_of: Option<Spanned<String>>,
    /// ADR 0035 §11: every instance of the composite is a scope root with
    /// this seed (`signal vendor --include` writes the included project's).
    #[serde(default)]
    #[schemars(range(min = 0))]
    pub(crate) seed: Option<u64>,
}

/// `[wiring]`.
#[derive(Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Wiring {
    /// Connections from an output port to an input port or parameter.
    #[serde(default)]
    #[schemars(with = "Vec<ConnectionEntry>")]
    pub(crate) connections: Vec<Spanned<ConnectionEntry>>,
}

/// One connection.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConnectionEntry {
    /// The source output port, `instance.port`.
    #[schemars(with = "String")]
    pub(crate) from: Spanned<String>,
    /// The target input port or parameter, `instance.port`.
    #[schemars(with = "String")]
    pub(crate) to: Spanned<String>,
    /// The factor applied to a signal source; 1 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "f64")]
    pub(crate) scale: Option<Spanned<f64>>,
}

/// `[exports]`.
#[derive(Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExportsSection {
    /// Exported inputs: each maps to one inner input port or a list of them.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, Targets>")]
    pub(crate) inputs: ExportTargets,
    /// Exported outputs: each maps to exactly one inner output port.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, OutputTarget>")]
    pub(crate) outputs: BTreeMap<Spanned<String>, Spanned<OutputTarget>>,
    /// Exported parameters: each maps to one inner parameter or a list of them.
    #[serde(default)]
    #[schemars(with = "BTreeMap<String, Targets>")]
    pub(crate) parameters: ExportTargets,
}

fn schema_version(_: &mut SchemaGenerator) -> Schema {
    json_schema!({ "type": "integer", "const": 1 })
}
