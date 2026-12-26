//! Ports, parameters, slots and maps as the files write them.

use std::collections::BTreeMap;
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde::de::{self, MapAccess, Visitor};
use toml::Spanned;

/// A port of an interface (ADR 0037 §3): `"<kind>"` (a signal of that kind
/// at rate 1), `"events"` (an event port), or a table. ADR 0045 §1: the
/// empty table `{}`, or a table with `auto = true`, is an **auto** port,
/// whose unwritten `shape`, `rate`, `kind`, `unit` and `range` are inferred
/// from what it is connected to; every other declaration is typed, its
/// unwritten fields `signal`, 1, `generic` and none.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PortSpec {
    /// `"signal"`, `"events"` or a vector width.
    pub(crate) shape: ShapeSpec,
    /// The rate divisor, at least 1.
    pub(crate) rate: u32,
    /// The kind, `PortKind`'s snake-case name.
    pub(crate) kind: String,
    /// Presentation only.
    pub(crate) unit: Option<String>,
    /// Presentation only.
    pub(crate) range: Option<(f64, f64)>,
    /// Presentation only.
    pub(crate) group: Option<String>,
    /// ADR 0045 §1: whether it is an auto port.
    pub(crate) auto: bool,
    /// ADR 0044 §2: its role in a slot with `voices`.
    pub(crate) voice: Option<crate::slot::Voice>,
    /// Which of its fields are written (pinned, in an auto port).
    pub(crate) written: Written,
}

/// Which fields of a port's table are written (ADR 0045 §1). `unit = ""`
/// and `range = []` are written: in an auto port they pin "none".
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Written {
    pub(crate) shape: bool,
    pub(crate) rate: bool,
    pub(crate) kind: bool,
    pub(crate) unit: bool,
    pub(crate) range: bool,
}

/// A port's shape as written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShapeSpec {
    Signal,
    Events,
    Vector(u32),
}

/// The kinds a port may declare: `PortKind`'s names.
pub(crate) const KINDS: [&str; 8] = [
    "audio",
    "control",
    "gate",
    "trigger",
    "frequency",
    "gain",
    "phase",
    "generic",
];

impl<'de> Deserialize<'de> for PortSpec {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PortVisitor;

        fn kind<E: de::Error>(kind: String) -> Result<String, E> {
            if KINDS.contains(&kind.as_str()) {
                Ok(kind)
            } else {
                Err(E::custom(format!(
                    "unknown kind `{kind}`; kinds: {}",
                    KINDS.join(", ")
                )))
            }
        }

        impl<'de> Visitor<'de> for PortVisitor {
            type Value = PortSpec;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a kind (`\"audio\"`), `\"events\"`, or a table `{ auto, shape, rate, kind, unit, range, group, voice }`",
                )
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<PortSpec, E> {
                let (shape, kind) = if value == "events" {
                    (ShapeSpec::Events, "generic".to_owned())
                } else {
                    (ShapeSpec::Signal, kind(value.to_owned())?)
                };
                Ok(PortSpec {
                    shape,
                    rate: 1,
                    kind,
                    unit: None,
                    range: None,
                    group: None,
                    auto: false,
                    voice: None,
                    written: Written::default(),
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<PortSpec, A::Error> {
                let mut port = PortSpec {
                    shape: ShapeSpec::Signal,
                    rate: 1,
                    kind: "generic".to_owned(),
                    unit: None,
                    range: None,
                    group: None,
                    auto: false,
                    voice: None,
                    written: Written::default(),
                };
                let mut keys = 0;
                while let Some(key) = map.next_key::<String>()? {
                    keys += 1;
                    match key.as_str() {
                        "auto" => {
                            if !map.next_value::<bool>()? {
                                return Err(de::Error::custom(
                                    "`auto` takes only `true` (ADR 0045 §1); a port that writes its fields without `auto` is typed, so leave `auto` out",
                                ));
                            }
                            port.auto = true;
                        }
                        "shape" => {
                            port.shape = map.next_value::<ShapeValue>()?.0;
                            port.written.shape = true;
                        }
                        "rate" => {
                            let rate = map.next_value::<u32>()?;
                            if rate == 0 {
                                return Err(de::Error::custom("`rate` is a divisor, at least 1"));
                            }
                            port.rate = rate;
                            port.written.rate = true;
                        }
                        "kind" => {
                            port.kind = kind(map.next_value::<String>()?)?;
                            port.written.kind = true;
                        }
                        "unit" => {
                            port.unit = Some(map.next_value::<String>()?);
                            port.written.unit = true;
                        }
                        "range" => {
                            // `[]`: no range (ADR 0045 §1, pinned in an auto port).
                            port.range = match map.next_value::<Vec<f64>>()?.as_slice() {
                                [] => None,
                                [min, max] => Some((*min, *max)),
                                _ => {
                                    return Err(de::Error::custom(
                                        "`range` is `[min, max]`, or `[]` for none",
                                    ));
                                }
                            };
                            port.written.range = true;
                        }
                        "group" => port.group = Some(map.next_value::<String>()?),
                        "voice" => {
                            let name = map.next_value::<String>()?;
                            port.voice = Some(crate::slot::Voice::named(&name).ok_or_else(|| {
                                de::Error::custom(format!(
                                    "unknown voice role `{name}`; roles: shared, each, sum, alloc (ADR 0044 §2)"
                                ))
                            })?);
                        }
                        other => {
                            return Err(de::Error::unknown_field(
                                other,
                                &[
                                    "auto", "shape", "rate", "kind", "unit", "range", "group",
                                    "voice",
                                ],
                            ));
                        }
                    }
                }
                // ADR 0045 §6: a port with a role is typed.
                if port.auto && port.voice.is_some() {
                    return Err(de::Error::custom(
                        "a port with `voice` is typed, not auto (ADR 0045 §6): write its fields without `auto`",
                    ));
                }
                // ADR 0045 §1: the empty table is an auto port.
                if keys == 0 {
                    port.auto = true;
                }
                Ok(port)
            }
        }

        deserializer.deserialize_any(PortVisitor)
    }
}

/// `shape = "signal" | "events" | { vector = N }`.
pub(super) struct ShapeValue(pub(super) ShapeSpec);

impl<'de> Deserialize<'de> for ShapeValue {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ShapeVisitor;

        impl<'de> Visitor<'de> for ShapeVisitor {
            type Value = ShapeValue;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("`\"signal\"`, `\"events\"` or `{ vector = <width> }`")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<ShapeValue, E> {
                match value {
                    "signal" => Ok(ShapeValue(ShapeSpec::Signal)),
                    "events" => Ok(ShapeValue(ShapeSpec::Events)),
                    other => Err(E::custom(format!(
                        "unknown shape `{other}`; shapes: \"signal\", \"events\", {{ vector = <width> }}"
                    ))),
                }
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<ShapeValue, A::Error> {
                let mut width = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "vector" => width = Some(map.next_value::<u32>()?),
                        other => return Err(de::Error::unknown_field(other, &["vector"])),
                    }
                }
                match width {
                    Some(0) | None => Err(de::Error::custom(
                        "a vector shape is `{ vector = <width> }`, width at least 1",
                    )),
                    Some(width) => Ok(ShapeValue(ShapeSpec::Vector(width))),
                }
            }
        }

        deserializer.deserialize_any(ShapeVisitor)
    }
}

impl JsonSchema for PortSpec {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "PortSpec".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "An interface port (ADR 0037 §3): a kind (a signal of that kind at rate 1), \"events\", or a table. The empty table {}, or a table with auto = true, is an auto port (ADR 0045 §1): its unwritten shape, rate, kind, unit and range are inferred from its connections; unit = \"\" and range = [] pin none.",
            "anyOf": [
                { "enum": ["audio", "control", "gate", "trigger", "frequency", "gain", "phase", "generic", "events"] },
                {
                    "type": "object",
                    "properties": {
                        "auto": { "const": true },
                        "shape": {
                            "anyOf": [
                                { "enum": ["signal", "events"] },
                                {
                                    "type": "object",
                                    "properties": { "vector": { "type": "integer", "minimum": 1 } },
                                    "required": ["vector"],
                                    "additionalProperties": false
                                }
                            ]
                        },
                        "rate": { "type": "integer", "minimum": 1 },
                        "kind": { "enum": ["audio", "control", "gate", "trigger", "frequency", "gain", "phase", "generic"] },
                        "unit": { "type": "string" },
                        "range": {
                            "anyOf": [
                                { "type": "array", "items": { "type": "number" }, "minItems": 2, "maxItems": 2 },
                                { "type": "array", "maxItems": 0 }
                            ]
                        },
                        "group": { "type": "string" },
                        "voice": {
                            "description": "ADR 0044 §2: the port's role in a slot with `voices` (shared, each, sum, alloc); only on a typed port.",
                            "enum": ["shared", "each", "sum", "alloc"]
                        }
                    },
                    "additionalProperties": false
                }
            ]
        })
    }
}

/// An interface parameter (ADR 0037 §3): a name with an optional `unit` and
/// `group`; its range and default come from the content.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ParamSpec {
    /// Presentation only.
    #[serde(default)]
    pub(crate) unit: Option<String>,
    /// Presentation only.
    #[serde(default)]
    pub(crate) group: Option<String>,
}

/// A slot's `slot` key (ADR 0037 §2): a template name (`"lib.deck"`, short
/// for `{ from = "lib.deck" }`) or a table declaring the interface.
pub(crate) struct SlotSpec {
    /// The template it starts from, if any, and the value's span.
    pub(crate) from: Option<Spanned<String>>,
    /// Template ports and parameters dropped.
    pub(crate) remove: Vec<Spanned<String>>,
    /// Inputs added or retyped.
    pub(crate) inputs: BTreeMap<Spanned<String>, Spanned<PortSpec>>,
    /// Outputs added or retyped.
    pub(crate) outputs: BTreeMap<Spanned<String>, Spanned<PortSpec>>,
    /// Parameters added or replaced.
    pub(crate) parameters: BTreeMap<Spanned<String>, Spanned<ParamSpec>>,
}

impl<'de> Deserialize<'de> for SlotSpec {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SlotVisitor;

        impl<'de> Visitor<'de> for SlotVisitor {
            type Value = SlotSpec;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a template name (`\"lib.deck\"`) or an interface table `{ from, remove, inputs, outputs, parameters }`",
                )
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<SlotSpec, E> {
                // The string's span is the `slot` value's own.
                Ok(SlotSpec {
                    from: Some(Spanned::new(0..0, value.to_owned())),
                    remove: Vec::new(),
                    inputs: BTreeMap::new(),
                    outputs: BTreeMap::new(),
                    parameters: BTreeMap::new(),
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<SlotSpec, A::Error> {
                let mut slot = SlotSpec {
                    from: None,
                    remove: Vec::new(),
                    inputs: BTreeMap::new(),
                    outputs: BTreeMap::new(),
                    parameters: BTreeMap::new(),
                };
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "from" => slot.from = Some(map.next_value()?),
                        "remove" => slot.remove = map.next_value()?,
                        "inputs" => slot.inputs = map.next_value()?,
                        "outputs" => slot.outputs = map.next_value()?,
                        "parameters" => slot.parameters = map.next_value()?,
                        other => {
                            return Err(de::Error::unknown_field(
                                other,
                                &["from", "remove", "inputs", "outputs", "parameters"],
                            ));
                        }
                    }
                }
                Ok(slot)
            }
        }

        deserializer.deserialize_any(SlotVisitor)
    }
}

impl JsonSchema for SlotSpec {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SlotSpec".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let port = generator.subschema_for::<PortSpec>();
        let parameter = generator.subschema_for::<ParamSpec>();
        json_schema!({
            "description": "A slot's interface (ADR 0037 §2): a template name (lib.<name> or interfaces/<name>.toml), or a table declaring it, optionally from a template with ports removed, added or retyped.",
            "anyOf": [
                { "type": "string" },
                {
                    "type": "object",
                    "properties": {
                        "from": { "type": "string" },
                        "remove": { "type": "array", "items": { "type": "string" } },
                        "inputs": { "type": "object", "additionalProperties": port },
                        "outputs": { "type": "object", "additionalProperties": port },
                        "parameters": { "type": "object", "additionalProperties": parameter }
                    },
                    "additionalProperties": false
                }
            ]
        })
    }
}

/// A `map` value (ADR 0037 §4): the content's port or parameter a slot port
/// matches, or `false`, deliberately unmatched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MapValue {
    Name(String),
    Unmatched,
}

impl<'de> Deserialize<'de> for MapValue {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor;

        impl<'de> Visitor<'de> for MapVisitor {
            type Value = MapValue;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("the content's port or parameter name, or `false`")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<MapValue, E> {
                Ok(MapValue::Name(value.to_owned()))
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<MapValue, E> {
                if value {
                    Err(E::custom(
                        "`map` takes a name or `false` (deliberately unmatched); `true` means nothing",
                    ))
                } else {
                    Ok(MapValue::Unmatched)
                }
            }
        }

        deserializer.deserialize_any(MapVisitor)
    }
}
