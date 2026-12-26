//! The port types a slot's wires give its `auto` ports: inferred to a fixed
//! point over the slots of one level.

use std::collections::{BTreeMap, BTreeSet};

use signal_core::{PortKind, PortShape, Registry};
use signal_graph::{CompositeDef, ModulePort};

use super::interface::{AutoEnd, AutoFrom, Field, Interface, InterfacePort, Role};
use super::{PortType, Retyped, SlotResolution};
use crate::locate::DefSpans;
use crate::model::MapValue;

/// The auto ports of `after`'s slots whose effective type differs from the
/// same slot's same port in `before` (a slot or port in only one of them
/// is no retype), in `after`'s order.
pub fn retyped(before: &[SlotResolution], after: &[SlotResolution]) -> Vec<Retyped> {
    let type_of = |p: &InterfacePort| PortType {
        shape: p.shape,
        rate: p.rate,
        kind: p.kind,
        unit: p.unit.clone(),
        range: p.range,
    };
    let mut found = Vec::new();
    for slot in after {
        let Some(old) = before.iter().find(|s| s.slot == slot.slot) else {
            continue;
        };
        for port in slot.interface.ports.iter().filter(|p| p.auto.is_some()) {
            let Some(was) = old
                .interface
                .ports
                .iter()
                .find(|p| p.name == port.name && p.role == port.role)
            else {
                continue;
            };
            let (b, a) = (type_of(was), type_of(port));
            if a != b {
                found.push(Retyped {
                    slot: slot.slot.clone(),
                    port: port.name.clone(),
                    before: b,
                    after: a,
                });
            }
        }
    }
    found
}

/// A port as the other end of a host wire sees it: its role, shape, rate
/// and kind.
#[derive(Clone, Copy)]
pub(super) struct Typed {
    pub(super) output: bool,
    pub(super) shape: PortShape,
    pub(super) rate: u32,
    pub(super) kind: PortKind,
}

pub(super) fn shape_text(shape: PortShape) -> String {
    crate::locate::shape_words(shape)
}

/// The written endpoint `instance.port`.
pub(super) fn split(endpoint: &str) -> Option<(&str, &str)> {
    endpoint.split_once('.')
}

/// The ports of every module the resolution asks about, computed once.
pub(super) struct Ports<'r> {
    pub(super) registry: &'r Registry,
    pub(super) cache: BTreeMap<String, Option<Vec<ModulePort>>>,
}

impl Ports<'_> {
    pub(super) fn of(&mut self, module: &str, defs: &[CompositeDef]) -> Option<&Vec<ModulePort>> {
        if !self.cache.contains_key(module) {
            let ports = signal_graph::ports_of(module, defs, self.registry).ok();
            self.cache.insert(module.to_owned(), ports);
        }
        self.cache.get(module).and_then(Option::as_ref)
    }
}

/// The type of a known end (ADR 0045 §2): what an auto port copies.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct EndType {
    pub(super) shape: PortShape,
    pub(super) rate: u32,
    pub(super) kind: PortKind,
    pub(super) unit: Option<String>,
    pub(super) range: Option<(f64, f64)>,
}

impl EndType {
    /// The default: a signal at rate 1 of kind `generic`, no unit, no range.
    const DEFAULT: EndType = EndType {
        shape: PortShape::Signal,
        rate: 1,
        kind: PortKind::Generic,
        unit: None,
        range: None,
    };

    fn of_module(port: &ModulePort) -> EndType {
        EndType {
            shape: port.shape,
            rate: port.rate.get(),
            kind: port.kind,
            unit: port.unit.clone(),
            range: port.range.map(|r| (r.min, r.max)),
        }
    }

    fn of_port(port: &InterfacePort) -> EndType {
        EndType {
            shape: port.shape,
            rate: port.rate,
            kind: port.kind,
            unit: port.unit.clone(),
            range: port.range,
        }
    }

    /// The auto port `port`'s effective type with `end` its defining end
    /// (`None`: the default): its pinned fields as written, the others
    /// copied.
    fn effective(port: &InterfacePort, end: Option<&EndType>) -> EndType {
        let end = end.unwrap_or(&EndType::DEFAULT);
        EndType {
            shape: if port.pinned(Field::Shape) {
                port.shape
            } else {
                end.shape
            },
            rate: if port.pinned(Field::Rate) {
                port.rate
            } else {
                end.rate
            },
            kind: if port.pinned(Field::Kind) {
                port.kind
            } else {
                end.kind
            },
            unit: if port.pinned(Field::Unit) {
                port.unit.clone()
            } else {
                end.unit.clone()
            },
            range: if port.pinned(Field::Range) {
                port.range
            } else {
                end.range
            },
        }
    }
}

/// An auto port resolved from an end: its effective type, where it comes
/// from, and the defining end as written (a host endpoint) if it is one.
pub(super) type Resolution = (EndType, AutoFrom, Option<String>);

/// The auto ports of one level, by slot and port.
pub(super) type ResolvedPorts = BTreeMap<(String, String), Resolution>;

/// One definition's level, as inference reads it (ADR 0045 §2–3).
pub(super) struct Level<'l> {
    /// Each slot's interface as written.
    pub(super) declared: &'l BTreeMap<&'l str, &'l Interface>,
    pub(super) spans: &'l DefSpans,
    pub(super) modules: &'l BTreeMap<&'l str, &'l str>,
    pub(super) defs: &'l [CompositeDef],
    /// The definition's name, `""` for the root.
    pub(super) name: &'l str,
}

/// What inference gives for one level.
pub(super) struct Inferred {
    /// Every slot's effective interface: its auto ports' fields resolved.
    pub(super) interfaces: BTreeMap<String, Interface>,
    /// The auto ports resolved from an end: the known ones.
    pub(super) resolved: ResolvedPorts,
}

impl Inferred {
    /// Whether the auto port `slot.port` is a known end.
    pub(super) fn known(&self, slot: &str, port: &str) -> bool {
        self.resolved
            .contains_key(&(slot.to_owned(), port.to_owned()))
    }

    /// The host endpoint, as written, that defines the auto port `slot.port`.
    pub(super) fn defining(&self, slot: &str, port: &str) -> Option<&str> {
        self.resolved
            .get(&(slot.to_owned(), port.to_owned()))?
            .2
            .as_deref()
    }
}

impl Level<'_> {
    /// The slot `slot`'s address: `/fx`, `rack/fx`.
    pub(super) fn slot_text(&self, slot: &str) -> String {
        self.qualified(slot)
    }

    /// A written endpoint or name qualified by the level: `/osc.out`,
    /// `rack/osc.out`.
    pub(super) fn qualified(&self, text: &str) -> String {
        if self.name.is_empty() {
            format!("/{text}")
        } else {
            format!("{}/{text}", self.name)
        }
    }

    /// The type of the written endpoint `endpoint` as a known end (ADR 0045
    /// §2), as a wire's source (`source`) or consumer: a module's port, a
    /// typed slot port, or an auto port in `resolved`. A parameter, an auto
    /// port not resolved from an end, or a port on the wrong side is none.
    pub(super) fn known(
        &self,
        ports: &mut Ports<'_>,
        resolved: &ResolvedPorts,
        endpoint: &str,
        source: bool,
    ) -> Option<EndType> {
        let (instance, port) = split(endpoint)?;
        let wanted = if source { Role::Output } else { Role::Input };
        if let Some(interface) = self.declared.get(instance) {
            let p = interface.port(port)?;
            if p.role != wanted {
                return None;
            }
            return match p.auto {
                None => Some(EndType::of_port(p)),
                Some(_) => resolved
                    .get(&(instance.to_owned(), port.to_owned()))
                    .map(|(end, _, _)| end.clone()),
            };
        }
        if self
            .spans
            .contents
            .get(instance)
            .is_some_and(|c| c.slot.is_some())
        {
            // A slot whose interface did not resolve (reported).
            return None;
        }
        let module = self.modules.get(instance)?;
        let p = ports
            .of(module, self.defs)?
            .iter()
            .find(|p| p.name == port)?;
        let direction = if source {
            signal_core::Direction::Out
        } else {
            signal_core::Direction::In
        };
        (!p.parameter && p.direction == direction).then(|| EndType::of_module(p))
    }

    /// The other ends of the wires on `slot.port` at this level, as written:
    /// the sources of an input, the consumers of an output, each once, in
    /// `str::cmp` order (ADR 0045 §2).
    fn ends(&self, slot: &str, port: &str, input: bool) -> BTreeSet<&str> {
        self.spans
            .connections
            .iter()
            .filter_map(|c| {
                let (here, there) = if input {
                    (&c.to.0, &c.from.0)
                } else {
                    (&c.from.0, &c.to.0)
                };
                (split(here) == Some((slot, port))).then_some(there.as_str())
            })
            .collect()
    }

    /// The content's port each slot port matches (ADR 0037 §4, by name and
    /// `map`), with its type: a content end (ADR 0045 §2).
    fn content_ends(&self, ports: &mut Ports<'_>) -> BTreeMap<(String, String), (EndType, String)> {
        let mut found = BTreeMap::new();
        for (slot, interface) in self.declared {
            let Some(module) = self.modules.get(slot) else {
                continue;
            };
            let Some(content) = ports.of(module, self.defs).cloned() else {
                continue;
            };
            let map = self
                .spans
                .contents
                .get(*slot)
                .and_then(|c| c.slot.as_ref())
                .map(|s| s.map.as_slice())
                .unwrap_or_default();
            for port in interface.ports.iter().filter(|p| p.role != Role::Parameter) {
                let candidate = match map.iter().find(|(key, ..)| *key == port.name) {
                    Some((_, _, MapValue::Unmatched, _)) => continue,
                    Some((_, _, MapValue::Name(target), _)) => target.as_str(),
                    None => port.name.as_str(),
                };
                let output = port.role == Role::Output;
                let Some(matched) = content.iter().find(|c| {
                    c.name == candidate
                        && !c.parameter
                        && (c.direction == signal_core::Direction::Out) == output
                }) else {
                    continue;
                };
                found.insert(
                    ((*slot).to_owned(), port.name.clone()),
                    (EndType::of_module(matched), candidate.to_owned()),
                );
            }
        }
        found
    }

    /// ADR 0045 §3: the auto ports of this level resolved in five stages,
    /// each reading only the ports earlier stages resolved, so the result
    /// is a pure function of the level's text and the content's types,
    /// whatever the order of the entries.
    pub(super) fn infer(&self, ports: &mut Ports<'_>) -> Inferred {
        let content = self.content_ends(ports);
        let autos: Vec<(&str, &InterfacePort)> = self
            .declared
            .iter()
            .flat_map(|(slot, interface)| {
                interface
                    .ports
                    .iter()
                    .filter(|p| p.auto.is_some() && p.role != Role::Parameter)
                    .map(move |p| (*slot, p))
            })
            .collect();
        let key = |slot: &str, port: &InterfacePort| (slot.to_owned(), port.name.clone());
        let mut resolved = ResolvedPorts::new();
        let from_content = |slot: &str, port: &InterfacePort| {
            content.get(&key(slot, port)).map(|(end, name)| {
                (
                    EndType::effective(port, Some(end)),
                    AutoFrom {
                        end: AutoEnd::Content,
                        port: Some(name.clone()),
                    },
                    None,
                )
            })
        };
        let from_host = |ports: &mut Ports<'_>,
                         resolved: &ResolvedPorts,
                         slot: &str,
                         port: &InterfacePort|
         -> Option<Resolution> {
            let input = port.role == Role::Input;
            self.ends(slot, &port.name, input)
                .into_iter()
                .find_map(|end| {
                    let found = self.known(ports, resolved, end, input)?;
                    Some((
                        EndType::effective(port, Some(&found)),
                        AutoFrom {
                            end: AutoEnd::Host,
                            port: Some(self.qualified(end)),
                        },
                        Some(end.to_owned()),
                    ))
                })
        };
        let inputs = || autos.iter().filter(|(_, p)| p.role == Role::Input);
        let outputs = || autos.iter().filter(|(_, p)| p.role == Role::Output);
        // 1: outputs of loaded slots whose port matched, from the content.
        for (slot, port) in outputs() {
            if let Some(found) = from_content(slot, port) {
                resolved.insert(key(slot, port), found);
            }
        }
        // 2: inputs from their first known host source (an output is known
        // here only if typed or resolved in stage 1).
        for (slot, port) in inputs() {
            if let Some(found) = from_host(ports, &resolved, slot, port) {
                resolved.insert(key(slot, port), found);
            }
        }
        // 3: inputs still open, from the content.
        for (slot, port) in inputs() {
            if !resolved.contains_key(&key(slot, port))
                && let Some(found) = from_content(slot, port)
            {
                resolved.insert(key(slot, port), found);
            }
        }
        // 4: outputs still open, from their first known consumer (an input
        // resolved in stage 2 or 3).
        for (slot, port) in outputs() {
            if !resolved.contains_key(&key(slot, port))
                && let Some(found) = from_host(ports, &resolved, slot, port)
            {
                resolved.insert(key(slot, port), found);
            }
        }
        // 5: inputs still open, from a source resolved in stage 4.
        for (slot, port) in inputs() {
            if !resolved.contains_key(&key(slot, port))
                && let Some(found) = from_host(ports, &resolved, slot, port)
            {
                resolved.insert(key(slot, port), found);
            }
        }
        // The rest: the default, which is no known end.
        let interfaces = self
            .declared
            .iter()
            .map(|(slot, interface)| {
                let mut effective = (*interface).clone();
                for port in &mut effective.ports {
                    if port.auto.is_none() || port.role == Role::Parameter {
                        continue;
                    }
                    let (end, from) = match resolved.get(&key(slot, port)) {
                        Some((end, from, _)) => (end.clone(), from.clone()),
                        None => (
                            EndType::effective(port, None),
                            AutoFrom {
                                end: AutoEnd::Default,
                                port: None,
                            },
                        ),
                    };
                    port.shape = end.shape;
                    port.rate = end.rate;
                    port.kind = end.kind;
                    port.unit = end.unit;
                    port.range = end.range;
                    if let Some(auto) = &mut port.auto {
                        auto.from = from;
                    }
                }
                ((*slot).to_owned(), effective)
            })
            .collect();
        Inferred {
            interfaces,
            resolved,
        }
    }
}
