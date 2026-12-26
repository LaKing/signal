//! An instance's entry as the files write it.

use std::collections::BTreeMap;
use std::fmt;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde::de::{self, MapAccess, Visitor};
use toml::Spanned;

use super::ports::{MapValue, SlotSpec};

/// An instance: `{ module = "<ref>", gpu = "<device>", pattern = "<name>", <parameter> = <number>, … }`,
/// or an included project (`{ project = "<path>", seed, set, … }`, ADR 0035
/// §1), or a slot (`{ slot = <interface>, load, map, seed, set, … }`, ADR
/// 0037 §2). Exactly one of `module`, `project` and `slot`.
pub(crate) struct InstanceEntry {
    pub(crate) module: Option<Spanned<String>>,
    /// ADR 0035 §1: a project folder (or `.signal` file) included as this
    /// instance.
    pub(crate) project: Option<Spanned<String>>,
    /// ADR 0037 §2: the slot's own interface.
    pub(crate) slot: Option<Spanned<SlotSpec>>,
    /// ADR 0038 §3: a device slot's layout and role.
    pub(crate) device: Option<Spanned<DeviceSpec>>,
    /// ADR 0038 §3: a capture slot's WAV file (a project file) feeding it
    /// in offline renders.
    pub(crate) render: Option<Spanned<String>>,
    /// ADR 0037 §2: the slot's content, a module reference or a project path.
    pub(crate) load: Option<Spanned<String>>,
    /// ADR 0037 §4: overrides of the match, by slot port or parameter.
    pub(crate) map: Option<Spanned<MapEntries>>,
    /// ADR 0044 §1: a polyphonic slot's voices.
    pub(crate) voices: Option<Spanned<VoicesKey>>,
    /// ADR 0035 §1: an included project's seed scope; ADR 0051 §5:
    /// `"run"` on a slot that loads a module, a scope inheriting the run's.
    pub(crate) seed: Option<Spanned<SeedKey>>,
    /// ADR 0035 §1: overrides of the content's own parameters.
    pub(crate) set: Option<Spanned<SetEntries>>,
    /// M2.7-2: the GPU device a GPU-backed instance is pinned to, by id or
    /// index.
    pub(crate) gpu: Option<Spanned<String>>,
    /// ADR 0028 §3: the pattern file (`patterns/<name>.toml`) whose data the
    /// instance takes.
    pub(crate) pattern: Option<Spanned<String>>,
    /// ADR 0041: the instance's controls left out of snapshots, by
    /// parameter name (only in `project.toml`).
    pub(crate) snapshot_exclude: Option<Spanned<Vec<Spanned<String>>>>,
    pub(crate) parameters: BTreeMap<Spanned<String>, Spanned<f64>>,
}

/// ADR 0044 §1: `voices = N` or `voices = { count, assign, steal, legato,
/// sleep }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VoicesSpec {
    /// From 1 to [`crate::slot::MAX_VOICES`].
    pub(crate) count: u32,
    /// The allocator's legato.
    pub(crate) legato: bool,
    /// Sleeping voices (ADR 0044 §11): only the sounding ones are computed.
    pub(crate) sleep: bool,
}

/// The `voices` key as written: on a slot, its voices (a bare count is
/// checked where it is located, `count`); on a module instance, a number is
/// the value of its parameter `voices` (`std.voice_alloc`'s).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum VoicesKey {
    Count(i64),
    Number(f64),
    Table(VoicesSpec),
}

/// The `seed` key as written: a seed, or `"run"` (ADR 0051 §5: a scope
/// root that inherits the run's seed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SeedKey {
    Value(u64),
    Run,
}

impl<'de> Deserialize<'de> for SeedKey {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SeedVisitor;
        impl Visitor<'_> for SeedVisitor {
            type Value = SeedKey;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a seed from 0 to 2⁶³−1, or \"run\" (the run's seed)")
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<SeedKey, E> {
                Ok(SeedKey::Value(value))
            }
            fn visit_i64<E: de::Error>(self, value: i64) -> Result<SeedKey, E> {
                u64::try_from(value)
                    .map(SeedKey::Value)
                    .map_err(|_| E::custom(format!("a seed is 0 or more; {value} is not")))
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<SeedKey, E> {
                if value == "run" {
                    Ok(SeedKey::Run)
                } else {
                    Err(E::custom(format!(
                        "`seed = \"{value}\"`: a seed is a number, or \"run\" (the run's seed)"
                    )))
                }
            }
        }
        deserializer.deserialize_any(SeedVisitor)
    }
}

/// A count of voices, checked.
pub(crate) fn voice_count(value: i64) -> Result<u32, String> {
    u32::try_from(value)
        .ok()
        .filter(|n| (1..=crate::slot::MAX_VOICES).contains(n))
        .ok_or_else(|| {
            format!(
                "`voices` is a count from 1 to {}; {value} is outside it",
                crate::slot::MAX_VOICES
            )
        })
}

impl<'de> Deserialize<'de> for VoicesKey {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct VoicesVisitor;

        fn count<E: de::Error>(value: i64) -> Result<u32, E> {
            voice_count(value).map_err(E::custom)
        }

        impl<'de> Visitor<'de> for VoicesVisitor {
            type Value = VoicesKey;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "a count from 1 to 64, or a table `{ count, assign, steal, legato, sleep }`",
                )
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<VoicesKey, E> {
                Ok(VoicesKey::Count(value))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<VoicesKey, E> {
                self.visit_i64(i64::try_from(value).unwrap_or(i64::MAX))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<VoicesKey, E> {
                Ok(VoicesKey::Number(value))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<VoicesKey, A::Error> {
                let mut found = None;
                let mut legato = false;
                let mut sleep = true;
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "count" => found = Some(count(map.next_value::<i64>()?)?),
                        "assign" => {
                            let value = map.next_value::<String>()?;
                            if value != "rotate" {
                                return Err(de::Error::custom(format!(
                                    "`assign = \"{value}\"`: only `\"rotate\"` is built (ADR 0044 §10)"
                                )));
                            }
                        }
                        "steal" => {
                            let value = map.next_value::<String>()?;
                            if value != "oldest" {
                                return Err(de::Error::custom(format!(
                                    "`steal = \"{value}\"`: only `\"oldest\"` is built (ADR 0044 §10)"
                                )));
                            }
                        }
                        "legato" => legato = map.next_value::<bool>()?,
                        "sleep" => sleep = map.next_value::<bool>()?,
                        other => {
                            return Err(de::Error::unknown_field(
                                other,
                                &["count", "assign", "steal", "legato", "sleep"],
                            ));
                        }
                    }
                }
                let count = found.ok_or_else(|| de::Error::missing_field("count"))?;
                Ok(VoicesKey::Table(VoicesSpec {
                    count,
                    legato,
                    sleep,
                }))
            }
        }

        deserializer.deserialize_any(VoicesVisitor)
    }
}

/// A slot's `map` table: slot port or parameter → content name or `false`.
pub(crate) type MapEntries = BTreeMap<Spanned<String>, Spanned<MapValue>>;

/// A `set` table: content parameter → value.
pub(crate) type SetEntries = BTreeMap<Spanned<String>, Spanned<f64>>;

impl<'de> Deserialize<'de> for InstanceEntry {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EntryVisitor;

        impl<'de> Visitor<'de> for EntryVisitor {
            type Value = InstanceEntry;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(
                    "an instance table `{ module = \"<ref>\", gpu = \"<device>\", pattern = \"<name>\", <parameter> = <number>, … }`, `{ project = \"<path>\", … }` or `{ slot = <interface>, load = \"<content>\", … }`",
                )
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<InstanceEntry, A::Error> {
                let mut entry = InstanceEntry {
                    module: None,
                    project: None,
                    slot: None,
                    device: None,
                    render: None,
                    load: None,
                    map: None,
                    voices: None,
                    seed: None,
                    set: None,
                    gpu: None,
                    pattern: None,
                    snapshot_exclude: None,
                    parameters: BTreeMap::new(),
                };
                let mut voices_key = None;
                while let Some(key) = map.next_key::<Spanned<String>>()? {
                    match key.get_ref().as_str() {
                        "module" => entry.module = Some(map.next_value()?),
                        "project" => entry.project = Some(map.next_value()?),
                        "slot" => entry.slot = Some(map.next_value()?),
                        "device" => entry.device = Some(map.next_value()?),
                        "render" => entry.render = Some(map.next_value()?),
                        "load" => entry.load = Some(map.next_value()?),
                        "map" => entry.map = Some(map.next_value()?),
                        "voices" => {
                            voices_key = Some(key.span());
                            entry.voices = Some(map.next_value()?);
                        }
                        "seed" => entry.seed = Some(map.next_value()?),
                        "set" => entry.set = Some(map.next_value()?),
                        "gpu" => entry.gpu = Some(map.next_value()?),
                        "pattern" => entry.pattern = Some(map.next_value()?),
                        "snapshot_exclude" => entry.snapshot_exclude = Some(map.next_value()?),
                        _ => {
                            entry
                                .parameters
                                .insert(key, map.next_value::<Spanned<f64>>()?);
                        }
                    }
                }
                let kinds = [
                    entry.module.is_some(),
                    entry.project.is_some(),
                    entry.slot.is_some(),
                    entry.device.is_some(),
                ];
                match kinds.iter().filter(|k| **k).count() {
                    0 => return Err(de::Error::missing_field("module")),
                    1 => {}
                    _ => {
                        return Err(de::Error::custom(
                            "an instance has exactly one of `module`, `project`, `slot` and `device`",
                        ));
                    }
                }
                if entry.slot.is_none() {
                    for (key, given) in [
                        ("load", entry.load.is_some()),
                        ("map", entry.map.is_some()),
                        ("voices", entry.voices.is_some() && entry.module.is_none()),
                    ] {
                        if given {
                            return Err(de::Error::custom(format!(
                                "`{key}` is a slot's key (`slot = …`, ADR 0037)"
                            )));
                        }
                    }
                }
                // ADR 0044 §1: on a module instance a number is a parameter
                // value (`std.voice_alloc`'s `voices`); the table is a slot's.
                if entry.module.is_some()
                    && let Some(voices) = entry.voices.take()
                {
                    let span = voices.span();
                    let value = match *voices.get_ref() {
                        VoicesKey::Count(n) => n as f64,
                        VoicesKey::Number(x) => x,
                        VoicesKey::Table(_) => {
                            return Err(de::Error::custom(
                                "a `voices` table is a slot's key (`slot = …`, ADR 0044 §1)",
                            ));
                        }
                    };
                    entry.parameters.insert(
                        Spanned::new(voices_key.unwrap_or(span.clone()), "voices".to_owned()),
                        Spanned::new(span, value),
                    );
                }
                if entry.device.is_none() && entry.render.is_some() {
                    return Err(de::Error::custom(
                        "`render` is a capture slot's key (`device = { capture = … }`, ADR 0038 §3)",
                    ));
                }
                if entry.module.is_some() || entry.device.is_some() {
                    for (key, given) in
                        [("seed", entry.seed.is_some()), ("set", entry.set.is_some())]
                    {
                        if given {
                            return Err(de::Error::custom(format!(
                                "`{key}` applies to an included project or a slot, not to a module instance or a device slot"
                            )));
                        }
                    }
                }
                Ok(entry)
            }
        }

        deserializer.deserialize_map(EntryVisitor)
    }
}

impl JsonSchema for InstanceEntry {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "InstanceEntry".into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let module = generator.subschema_for::<ModuleRef>();
        let slot = generator.subschema_for::<SlotSpec>();
        let device = generator.subschema_for::<DeviceSpec>();
        json_schema!({
            "description": "An instance: its module (`module`), or an included project (`project`, a folder path, ADR 0035), or a slot (`slot`, its interface, with optional `load` and `map`, ADR 0037), or a device slot (`device`, its layout and role, ADR 0038; only at the top of project.toml); exactly one of the four. A module instance may take a GPU device pin (`gpu`) and a pattern (`pattern`); a project or a slot a `seed` and `set` overrides. Every other key is a parameter value.",
            "type": "object",
            "properties": {
                "module": module,
                "project": { "type": "string" },
                "slot": slot,
                "device": device,
                "render": {
                    "description": "ADR 0038 §3: a capture slot's WAV file, relative to the project folder (a project file), feeding its outputs in offline renders.",
                    "type": "string"
                },
                "load": { "type": "string" },
                "map": {
                    "type": "object",
                    "additionalProperties": { "anyOf": [{ "type": "string" }, { "const": false }] }
                },
                "voices": {
                    "description": "ADR 0044 §1: a slot's voices, a count from 1 to 64 or a table { count, assign = \"rotate\", steal = \"oldest\", legato, sleep } (sleep, default true: only the sounding voices are computed, §11).",
                    "anyOf": [
                        { "type": "integer", "minimum": 1, "maximum": 64 },
                        {
                            "type": "object",
                            "properties": {
                                "count": { "type": "integer", "minimum": 1, "maximum": 64 },
                                "assign": { "const": "rotate" },
                                "steal": { "const": "oldest" },
                                "legato": { "type": "boolean" },
                                "sleep": { "type": "boolean" }
                            },
                            "required": ["count"],
                            "additionalProperties": false
                        }
                    ]
                },
                "seed": { "anyOf": [{ "type": "integer", "minimum": 0 }, { "const": "run" }] },
                "set": { "type": "object", "additionalProperties": { "type": "number" } },
                "gpu": { "type": "string", "minLength": 1 },
                "pattern": { "type": "string", "pattern": "^[a-z][a-z0-9_]*$" },
                "snapshot_exclude": {
                    "description": "ADR 0041: the instance's controls (its parameters, or a composite's exported ones) left out of snapshots; only in project.toml.",
                    "type": "array",
                    "items": { "type": "string", "pattern": "^[a-z][a-z0-9_]*$" },
                    "uniqueItems": true
                }
            },
            "oneOf": [
                { "required": ["module"] },
                { "required": ["project"] },
                { "required": ["slot"] },
                { "required": ["device"] }
            ],
            "additionalProperties": { "type": "number" }
        })
    }
}

/// ADR 0038 §2: a play side's layout, by name, or discrete: its ports'
/// names, in channel order (an array: TOML tables keep no order here).
#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(untagged)]
pub(crate) enum PlaySpec {
    /// `mono`, `stereo`, `quad`, `5.1` or `7.1`.
    Layout(String),
    /// A discrete layout's ports (or a control slot's values), in channel
    /// order.
    Discrete(Vec<String>),
}

/// ADR 0038 §3: a device slot, `device = { play = "stereo", role = "cue" }`:
/// the layout of what the project plays to the machine, and the role it
/// plays as. The project names no device and no channel.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeviceSpec {
    /// The play side's layout: `mono`, `stereo`, `quad`, `5.1` or `7.1`,
    /// or a discrete layout, its ports' names in channel order (`["kick",
    /// "snare"]`, ADR 0038 §2).
    #[serde(default)]
    #[schemars(with = "Option<PlaySpec>")]
    pub(crate) play: Option<Spanned<PlaySpec>>,
    /// The capture side's layout: `mono` or `stereo` (ADR 0038 §7), or a
    /// discrete layout, its channels' names in order (`["vox", "gtr"]`,
    /// ADR 0038 §2); a control slot's values, by name (`kind = "osc"` or
    /// `"midi"`, ADR 0057 §1).
    #[serde(default)]
    #[schemars(with = "Option<PlaySpec>")]
    pub(crate) capture: Option<Spanned<PlaySpec>>,
    /// What it is for, `[a-z][a-z0-9_]*`; `main` when absent.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub(crate) role: Option<Spanned<String>>,
    /// Which machine family supplies it: `audio`, the default and the only
    /// kind built.
    #[serde(default)]
    #[schemars(with = "Option<String>")]
    pub(crate) kind: Option<Spanned<String>>,
}

/// A module reference. Its schema is replaced by the registry's type names
/// when the schema is generated (`crate::schema`).
pub(crate) struct ModuleRef;

impl JsonSchema for ModuleRef {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ModuleRef".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({ "type": "string" })
    }
}
