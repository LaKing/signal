//! The targets of an export as the files write them.

use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use toml::Spanned;

/// The inner ports of an exported input or parameter: one, or a list.
pub(crate) enum Targets {
    /// A single port, `instance.port`; its span is the enclosing value's.
    One(String),
    /// A list of ports (fan-out).
    Many(Vec<Spanned<String>>),
    /// M2.13-2: `{ to = <port or list>, group = "<name>" }`, the same ports
    /// with the group the schematic shows the export in (presentation only);
    /// ADR 0042: an exported parameter's table may give its own range,
    /// `min = <number>, max = <number>` (both or neither).
    Table {
        to: Box<Targets>,
        group: Option<String>,
        range: Option<(f64, f64)>,
        /// ADR 0043: an exported parameter's value set, `values = [{ value
        /// = 0, label = "sine" }, …]` (not with `min` and `max`).
        values: Option<Vec<(f64, String)>>,
    },
}

/// One entry of an export's value set (ADR 0043).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ValueEntry {
    pub(super) value: f64,
    label: String,
}

impl Targets {
    /// The schematic's group of the export, if the table form names one.
    pub(crate) fn group(&self) -> Option<&str> {
        match self {
            Targets::Table { group, .. } => group.as_deref(),
            _ => None,
        }
    }

    /// ADR 0042: the export's own range `(min, max)`, if the table gives one.
    pub(crate) fn range(&self) -> Option<(f64, f64)> {
        match self {
            Targets::Table { range, .. } => *range,
            _ => None,
        }
    }

    /// ADR 0043: the export's own value set, if the table gives one.
    pub(crate) fn values(&self) -> Option<&[(f64, String)]> {
        match self {
            Targets::Table { values, .. } => values.as_deref(),
            _ => None,
        }
    }
}

/// The inner port of an exported output: `"instance.port"`, or (M2.13-2)
/// `{ from = "instance.port", group = "<name>" }` with the group the
/// schematic shows it in.
pub(crate) struct OutputTarget {
    pub(crate) from: String,
    pub(crate) group: Option<String>,
}

impl<'de> Deserialize<'de> for OutputTarget {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OutputVisitor;

        impl<'de> Visitor<'de> for OutputVisitor {
            type Value = OutputTarget;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                // The plain form's wording, which a list (the common mistake) is told.
                f.write_str("a string")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<OutputTarget, E> {
                Ok(OutputTarget {
                    from: value.to_owned(),
                    group: None,
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<OutputTarget, A::Error> {
                let (mut from, mut group) = (None, None);
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "from" => from = Some(map.next_value::<String>()?),
                        "group" => group = Some(map.next_value::<String>()?),
                        other => {
                            return Err(de::Error::unknown_field(other, &["from", "group"]));
                        }
                    }
                }
                let from = from.ok_or_else(|| de::Error::missing_field("from"))?;
                Ok(OutputTarget { from, group })
            }
        }

        deserializer.deserialize_any(OutputVisitor)
    }
}

impl JsonSchema for OutputTarget {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "OutputTarget".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "One inner output port `instance.port`, or a table with it as `from` and the schematic's `group` of the export.",
            "anyOf": [
                { "type": "string" },
                {
                    "type": "object",
                    "properties": { "from": { "type": "string" }, "group": { "type": "string" } },
                    "required": ["from"],
                    "additionalProperties": false
                }
            ]
        })
    }
}

impl<'de> Deserialize<'de> for Targets {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TargetsVisitor;

        impl<'de> Visitor<'de> for TargetsVisitor {
            type Value = Targets;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a port `instance.port`, a list of them, or a table `{ to = <port or list>, group = \"<name>\", min = <number>, max = <number> }`",
                )
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Targets, A::Error> {
                let (mut to, mut group, mut min, mut max) = (None, None, None, None);
                let mut values: Option<Vec<ValueEntry>> = None;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "to" => to = Some(map.next_value::<Targets>()?),
                        "group" => group = Some(map.next_value::<String>()?),
                        "min" => min = Some(map.next_value::<f64>()?),
                        "max" => max = Some(map.next_value::<f64>()?),
                        "values" => values = Some(map.next_value::<Vec<ValueEntry>>()?),
                        other => {
                            return Err(de::Error::unknown_field(
                                other,
                                &["to", "group", "min", "max", "values"],
                            ));
                        }
                    }
                }
                if values.is_some() && (min.is_some() || max.is_some()) {
                    return Err(de::Error::custom(
                        "an export takes a value set (`values`) or a range (`min`, `max`), not both: its range is the values' span (ADR 0043)",
                    ));
                }
                let values = match values {
                    None => None,
                    Some(entries) => {
                        if entries.is_empty() {
                            return Err(de::Error::custom("an export's `values` is empty"));
                        }
                        let mut set: Vec<(f64, String)> = Vec::new();
                        for entry in entries {
                            if !entry.value.is_finite() {
                                return Err(de::Error::custom(
                                    "an export's values must be finite numbers",
                                ));
                            }
                            if entry.label.trim().is_empty() {
                                return Err(de::Error::custom(format!(
                                    "the value {} of an export has no label",
                                    entry.value
                                )));
                            }
                            if set.iter().any(|(v, _)| *v == entry.value) {
                                return Err(de::Error::custom(format!(
                                    "the value {} is in an export's `values` twice",
                                    entry.value
                                )));
                            }
                            set.push((entry.value, entry.label));
                        }
                        set.sort_by(|a, b| a.0.total_cmp(&b.0));
                        Some(set)
                    }
                };
                let to = to.ok_or_else(|| de::Error::missing_field("to"))?;
                if matches!(to, Targets::Table { .. }) {
                    return Err(de::Error::custom(
                        "`to` is a port or a list of ports, not a table",
                    ));
                }
                let range = match (min, max) {
                    (None, None) => None,
                    (Some(min), Some(max)) => {
                        if !(min.is_finite() && max.is_finite()) {
                            return Err(de::Error::custom(
                                "an export's `min` and `max` must be finite numbers",
                            ));
                        }
                        if min > max {
                            return Err(de::Error::custom(format!(
                                "an export's `min` ({min}) is above its `max` ({max})"
                            )));
                        }
                        Some((min, max))
                    }
                    _ => {
                        return Err(de::Error::custom(
                            "an export's range takes both `min` and `max` (ADR 0042)",
                        ));
                    }
                };
                Ok(if group.is_none() && range.is_none() && values.is_none() {
                    to
                } else {
                    Targets::Table {
                        to: Box::new(to),
                        group,
                        range,
                        values,
                    }
                })
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Targets, E> {
                Ok(Targets::One(value.to_owned()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Targets, A::Error> {
                let mut ports = Vec::new();
                while let Some(port) = seq.next_element::<Spanned<String>>()? {
                    ports.push(port);
                }
                Ok(Targets::Many(ports))
            }
        }

        deserializer.deserialize_any(TargetsVisitor)
    }
}

impl JsonSchema for Targets {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Targets".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "One inner port `instance.port`, or a non-empty list of them (fan-out), or a table with them as `to`, the schematic's `group` of the export and (an exported parameter, ADR 0042) its own range `min` and `max`, both or neither, inside every target's range, or (ADR 0043) its value set `values` instead.",
            "anyOf": [
                { "type": "string" },
                { "type": "array", "items": { "type": "string" }, "minItems": 1 },
                {
                    "type": "object",
                    "properties": {
                        "to": {
                            "anyOf": [
                                { "type": "string" },
                                { "type": "array", "items": { "type": "string" }, "minItems": 1 }
                            ]
                        },
                        "group": { "type": "string" },
                        "min": { "type": "number" },
                        "max": { "type": "number" },
                        "values": {
                            "type": "array",
                            "minItems": 1,
                            "items": {
                                "type": "object",
                                "properties": { "value": { "type": "number" }, "label": { "type": "string" } },
                                "required": ["value", "label"],
                                "additionalProperties": false
                            }
                        }
                    },
                    "required": ["to"],
                    "dependentRequired": { "min": ["max"], "max": ["min"] },
                    "additionalProperties": false
                }
            ]
        })
    }
}
