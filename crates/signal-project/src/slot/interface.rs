//! An interface file read ([`parse_interface`]), and a slot's ports and
//! parameters resolved from it and the instance's own ([`resolve`]).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::Serialize;
use signal_core::{PortKind, PortShape};
use toml::Spanned;

use super::LIBRARY_TEMPLATE;
use crate::model::{InterfaceFile, KINDS, ParamSpec, PortSpec, ShapeSpec, SlotSpec};

/// What a port of an interface is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// An input port.
    Input,
    /// An output port.
    Output,
    /// A parameter.
    Parameter,
}

/// One port or parameter of an interface, with its declared type (ADR 0037
/// §3). A parameter is a signal of kind `generic` at rate 1 unless it says
/// otherwise; its range and default come from the content.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct InterfacePort {
    /// Its name.
    pub name: String,
    /// Input, output or parameter.
    pub role: Role,
    /// `signal`, `events` or `{"vector": N}`.
    #[serde(serialize_with = "shape_json")]
    pub shape: PortShape,
    /// Its rate divisor.
    pub rate: u32,
    /// Its kind.
    pub kind: PortKind,
    /// Presentation only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Presentation only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<(f64, f64)>,
    /// Presentation only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// ADR 0045: present on an auto port, whose fields above are then its
    /// effective type: the pinned ones as written, the others inferred.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto: Option<Auto>,
    /// ADR 0044 §2: its role in a slot with `voices`, as written; `None`
    /// for the default (`shared` for an input, `sum` for an output).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<Voice>,
}

/// A port's role in a polyphonic slot (ADR 0044 §2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Voice {
    /// An input every voice receives.
    Shared,
    /// A signal input fed per voice by the allocator's output of its name.
    Each,
    /// An output: the voices' outputs summed.
    Sum,
    /// The events input that feeds the slot's allocator.
    Alloc,
}

impl Voice {
    /// The name the field is written with.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Voice::Shared => "shared",
            Voice::Each => "each",
            Voice::Sum => "sum",
            Voice::Alloc => "alloc",
        }
    }

    /// The role of a written name.
    pub(crate) fn named(name: &str) -> Option<Voice> {
        [Voice::Shared, Voice::Each, Voice::Sum, Voice::Alloc]
            .into_iter()
            .find(|v| v.name() == name)
    }
}

impl InterfacePort {
    /// Whether `field` is pinned: written on an auto port, or any field of
    /// a typed port or a parameter.
    pub fn pinned(&self, field: Field) -> bool {
        self.auto
            .as_ref()
            .is_none_or(|auto| !auto.inferred.contains(&field))
    }
}

/// A field of a slot port that an auto port may infer (ADR 0045 §1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    /// `shape`.
    Shape,
    /// `rate`.
    Rate,
    /// `kind`.
    Kind,
    /// `unit`.
    Unit,
    /// `range`.
    Range,
}

/// The fields an auto port may infer, in their order.
pub(crate) const FIELDS: [Field; 5] = [
    Field::Shape,
    Field::Rate,
    Field::Kind,
    Field::Unit,
    Field::Range,
];

/// Which end typed an auto port (ADR 0045 §2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoEnd {
    /// A wire at the slot's level: a source of an input, a consumer of an
    /// output.
    Host,
    /// The content's matched port.
    Content,
    /// Nothing: a signal at rate 1 of kind `generic`, no unit, no range.
    Default,
}

/// Where an auto port's inferred fields come from: `describe`'s and
/// `graph`'s `auto.from` (ADR 0045 §9).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AutoFrom {
    /// The defining end's side.
    pub end: AutoEnd,
    /// The defining end: a host endpoint qualified by the level as
    /// [`SlotResolution::slot`](crate::slot::SlotResolution::slot) is (`/osc.out`, `rack/osc.out`), or the
    /// content's port name; `None` for the default.
    pub port: Option<String>,
}

/// What makes a port auto (ADR 0045 §1, §9).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Auto {
    /// The fields not pinned, in the order shape, rate, kind, unit, range.
    pub inferred: Vec<Field>,
    /// Their defining end, once resolved (a template's or a written
    /// interface's port: the default).
    pub from: AutoFrom,
}

pub(super) fn shape_json<S: serde::Serializer>(
    shape: &PortShape,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match shape {
        PortShape::Vector(width) => {
            use serde::ser::SerializeMap;
            let mut map = serializer.serialize_map(Some(1))?;
            map.serialize_entry("vector", width)?;
            map.end()
        }
        PortShape::Events => serializer.serialize_str("events"),
        _ => serializer.serialize_str("signal"),
    }
}

/// A resolved interface: its ports and parameters in the order of the
/// template, then of the slot's own entries (inputs, outputs, parameters,
/// each in name order); one namespace.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Interface {
    /// The template it started from, as written (`lib.deck`, `deck`), if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The template's description, if it gives one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Its ports and parameters.
    pub ports: Vec<InterfacePort>,
}

impl Interface {
    /// The port or parameter `name`.
    pub fn port(&self, name: &str) -> Option<&InterfacePort> {
        self.ports.iter().find(|p| p.name == name)
    }
}

/// A problem in a file: a byte offset and the message.
pub(crate) type Problem = (usize, String);

/// The `PortKind` of a kind name of [`KINDS`].
pub(crate) fn kind_of(name: &str) -> PortKind {
    match name {
        "audio" => PortKind::Audio,
        "control" => PortKind::Control,
        "gate" => PortKind::Gate,
        "trigger" => PortKind::Trigger,
        "frequency" => PortKind::Frequency,
        "gain" => PortKind::Gain,
        "phase" => PortKind::Phase,
        _ => PortKind::Generic,
    }
}

/// The name of `kind`, as written in an interface.
pub(crate) fn kind_name(kind: PortKind) -> &'static str {
    KINDS
        .iter()
        .copied()
        .find(|name| kind_of(name) == kind && (*name != "generic" || kind == PortKind::Generic))
        .unwrap_or("generic")
}

pub(super) fn port(name: &str, role: Role, spec: &PortSpec) -> InterfacePort {
    let auto = spec.auto.then(|| Auto {
        inferred: FIELDS
            .into_iter()
            .filter(|field| !match field {
                Field::Shape => spec.written.shape,
                Field::Rate => spec.written.rate,
                Field::Kind => spec.written.kind,
                Field::Unit => spec.written.unit,
                Field::Range => spec.written.range,
            })
            .collect(),
        from: AutoFrom {
            end: AutoEnd::Default,
            port: None,
        },
    });
    InterfacePort {
        name: name.to_owned(),
        role,
        shape: match spec.shape {
            ShapeSpec::Signal => PortShape::Signal,
            ShapeSpec::Events => PortShape::Events,
            ShapeSpec::Vector(width) => PortShape::Vector(width),
        },
        rate: spec.rate,
        kind: kind_of(&spec.kind),
        // ADR 0045 §1: in an auto port, `unit = ""` pins "no unit".
        unit: spec
            .unit
            .clone()
            .filter(|unit| !(spec.auto && unit.is_empty())),
        range: spec.range,
        group: spec.group.clone(),
        auto,
        voice: spec.voice,
    }
}

pub(super) fn parameter(name: &str, spec: &ParamSpec) -> InterfacePort {
    InterfacePort {
        name: name.to_owned(),
        role: Role::Parameter,
        shape: PortShape::Signal,
        rate: 1,
        kind: PortKind::Generic,
        unit: spec.unit.clone(),
        range: None,
        group: spec.group.clone(),
        auto: None,
        voice: None,
    }
}

/// The entries of a template or a slot table, in role order, each with its
/// key's span.
pub(super) fn entries<'s>(
    inputs: &'s BTreeMap<Spanned<String>, Spanned<PortSpec>>,
    outputs: &'s BTreeMap<Spanned<String>, Spanned<PortSpec>>,
    parameters: &'s BTreeMap<Spanned<String>, Spanned<ParamSpec>>,
) -> Vec<(usize, InterfacePort)> {
    let inputs = inputs
        .iter()
        .map(|(k, v)| (k.span().start, port(k.get_ref(), Role::Input, v.get_ref())));
    let outputs = outputs
        .iter()
        .map(|(k, v)| (k.span().start, port(k.get_ref(), Role::Output, v.get_ref())));
    let parameters = parameters
        .iter()
        .map(|(k, v)| (k.span().start, parameter(k.get_ref(), v.get_ref())));
    inputs.chain(outputs).chain(parameters).collect()
}

/// Whether `name` may name a port: `[a-z][a-z0-9_]*`, and not `from` or
/// `remove` (reserved in the `slot` table).
fn port_name_problem(name: &str) -> Option<String> {
    if !crate::valid_name(name) {
        Some(format!(
            "invalid port name `{name}`; names use a-z, 0-9, _ and start with a-z"
        ))
    } else if name == "from" || name == "remove" || name == "voices" {
        Some(format!(
            "`{name}` is reserved in a slot's interface and cannot name a port"
        ))
    } else {
        None
    }
}

/// Reads an interface template, `interfaces/<stem>.toml` (or a library
/// one, `library`), checking that its `name` is `stem`, and that a library
/// template's ports are all typed (ADR 0045 §5).
pub(crate) fn parse_interface(
    text: &str,
    stem: &str,
    library: bool,
) -> Result<Interface, Vec<Problem>> {
    let file: InterfaceFile = toml::from_str(text).map_err(|error| {
        let offset = error.span().map_or(0, |s| s.start);
        vec![(offset, error.message().trim().to_owned())]
    })?;
    let mut problems = Vec::new();
    if *file.schema_version.get_ref() != 1 {
        problems.push((
            file.schema_version.span().start,
            format!(
                "unsupported schema_version {}; this version of Signal reads 1",
                file.schema_version.get_ref()
            ),
        ));
    }
    let name = &file.interface.name;
    if !crate::valid_name(name.get_ref()) {
        problems.push((
            name.span().start,
            format!(
                "invalid interface name `{}`; names use a-z, 0-9, _ and start with a-z",
                name.get_ref()
            ),
        ));
    } else if name.get_ref() != stem {
        problems.push((
            name.span().start,
            format!(
                "interface `{}` must be defined in interfaces/{}.toml",
                name.get_ref(),
                name.get_ref()
            ),
        ));
    }
    let mut interface = Interface {
        description: file.interface.description.clone(),
        ..Interface::default()
    };
    for (offset, port) in entries(&file.inputs, &file.outputs, &file.parameters) {
        if let Some(problem) = port_name_problem(&port.name) {
            problems.push((offset, problem));
        } else if library && port.auto.is_some() {
            problems.push((
                offset,
                format!(
                    "`{}` is an auto port; a library interface's ports are typed, a contract its contents fit (ADR 0045 §5)",
                    port.name
                ),
            ));
        } else if interface.port(&port.name).is_some() {
            problems.push((
                offset,
                format!(
                    "`{}` is declared more than once: inputs, outputs and parameters share one namespace",
                    port.name
                ),
            ));
        } else {
            interface.ports.push(port);
        }
    }
    if problems.is_empty() {
        Ok(interface)
    } else {
        Err(problems)
    }
}

/// The library templates (`lib.voice`, `lib.instrument`, `lib.deck`), read
/// once.
pub(crate) fn library_templates() -> &'static BTreeMap<String, Interface> {
    static TEMPLATES: OnceLock<BTreeMap<String, Interface>> = OnceLock::new();
    TEMPLATES.get_or_init(|| {
        signal_lib::interfaces()
            .iter()
            .filter_map(|file| {
                // The library's own test reads every template; one that does
                // not read is left out here and reported as unknown.
                let interface = parse_interface(file.text, file.name, true).ok()?;
                Some((format!("{LIBRARY_TEMPLATE}{}", file.name), interface))
            })
            .collect()
    })
}

/// Resolves a slot's `slot` key at `span` (ADR 0037 §2): its template from
/// `templates` (the project's `interfaces/`, by name) or the library, then
/// `remove`, then its own entries, each adding a port or retyping the
/// template's port of that name.
pub(crate) fn resolve(
    spec: &SlotSpec,
    span: usize,
    templates: &BTreeMap<String, Interface>,
) -> Result<Interface, Vec<Problem>> {
    let mut problems = Vec::new();
    let mut interface = Interface::default();
    if let Some(from) = &spec.from {
        let at = if from.span().end > 0 {
            from.span().start
        } else {
            span
        };
        let name = from.get_ref();
        let found = if name.starts_with(LIBRARY_TEMPLATE) {
            library_templates().get(name)
        } else {
            templates.get(name)
        };
        match found {
            Some(template) => {
                interface.ports = template.ports.clone();
                interface.description = template.description.clone();
            }
            None if name.starts_with(LIBRARY_TEMPLATE) => {
                let known: Vec<&str> = library_templates().keys().map(String::as_str).collect();
                problems.push((
                    at,
                    format!(
                        "unknown library interface `{name}`; library interfaces: {}",
                        known.join(", ")
                    ),
                ));
            }
            None => problems.push((
                at,
                format!("unknown interface `{name}`: interfaces/{name}.toml does not exist"),
            )),
        }
        interface.from = Some(name.clone());
    }
    let declared = entries(&spec.inputs, &spec.outputs, &spec.parameters);
    for removed in &spec.remove {
        let name = removed.get_ref();
        if declared.iter().any(|(_, p)| p.name == *name) {
            problems.push((
                removed.span().start,
                format!("`{name}` is both removed and declared"),
            ));
        } else if spec.from.is_none() {
            problems.push((
                removed.span().start,
                format!("`remove` drops a template's port; this slot has no `from` (`{name}`)"),
            ));
        } else if interface.port(name).is_none() && problems.is_empty() {
            problems.push((
                removed.span().start,
                format!(
                    "`{name}` is not a port or parameter of the interface `{}`",
                    spec.from.as_ref().map_or("", |f| f.get_ref())
                ),
            ));
        }
        interface.ports.retain(|p| p.name != *name);
    }
    let mut own: Vec<String> = Vec::new();
    for (offset, port) in declared {
        if let Some(problem) = port_name_problem(&port.name) {
            problems.push((offset, problem));
            continue;
        }
        if own.contains(&port.name) {
            problems.push((
                offset,
                format!(
                    "`{}` is declared more than once: inputs, outputs and parameters share one namespace",
                    port.name
                ),
            ));
            continue;
        }
        own.push(port.name.clone());
        match interface.ports.iter_mut().find(|p| p.name == port.name) {
            // A retype: the entry replaces the template's port of that name.
            Some(existing) => *existing = port,
            None => interface.ports.push(port),
        }
    }
    if problems.is_empty() {
        Ok(interface)
    } else {
        Err(problems)
    }
}
