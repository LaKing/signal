//! Rate converters inserted where a connection crosses rates.

use signal_core::{
    Direction, InstanceAddress, ModuleDescriptor, PortAddress, PortKind, PortShape, Registry,
};

use super::{OracleError, error, port_address};
use crate::Graph;

/// An instance's rate divisor (§16): the one its outputs, event ports and
/// parameters share (its signal inputs may differ), 1 without them.
pub(super) fn rate_of(descriptor: &ModuleDescriptor) -> Result<u64, OracleError> {
    let own = descriptor
        .ports
        .iter()
        .filter(|p| p.direction == Direction::Out || p.shape == PortShape::Events)
        .map(|p| p.rate.get())
        .chain(descriptor.parameters.iter().map(|p| p.rate.get()));
    let mut rate = None;
    for d in own {
        if rate.is_some_and(|r| r != d) {
            return error(format!("{}: mixed rate divisors", descriptor.type_name));
        }
        rate = Some(d);
    }
    Ok(u64::from(rate.unwrap_or(1)))
}

/// A port kind's name in a converter's type name (§16).
fn kind_name(kind: PortKind) -> Result<&'static str, OracleError> {
    Ok(match kind {
        PortKind::Audio => "audio",
        PortKind::Control => "control",
        PortKind::Gate => "gate",
        PortKind::Trigger => "trigger",
        PortKind::Frequency => "frequency",
        PortKind::Gain => "gain",
        PortKind::Phase => "phase",
        PortKind::Generic => "generic",
        _ => return error(format!("no converter name for kind {kind:?}")),
    })
}

/// `graph` with its implicit converters (§16), inserted here from the rule
/// as `docs/semantics.md` states it: a connection from a signal or vector
/// output at divisor *s* into an input of the same shape (or a signal into a
/// parameter) at *t* ≠ *s*, one a multiple of the other, runs through the
/// instance `<source instance>/<port>_d<t>` of type
/// `core.<hold|decimate>.d<s>.d<t>.<signal|vectorN>.<kind>` (hold when *s* is
/// the multiple), shared by every target of that source port at *t*: the
/// source feeds its `in` with scale 1, its `out` feeds the target with the
/// connection's scale. The type itself is the registry's.
pub(crate) fn with_converters(registry: &Registry, graph: &Graph) -> Result<Graph, OracleError> {
    let descriptor = |address: &InstanceAddress| {
        let instance = graph.instances.iter().find(|i| i.address == *address)?;
        Some(registry.get(&instance.type_name)?.descriptor)
    };
    let mut out = Graph {
        version: graph.version,
        instances: graph.instances.clone(),
        connections: Vec::new(),
        sleep: graph.sleep.clone(),
    };
    let mut made: Vec<(PortAddress, u32)> = Vec::new();
    for c in &graph.connections {
        let (from, to) = (descriptor(&c.from.instance()), descriptor(&c.to.instance()));
        let source = from.and_then(|d| {
            d.ports
                .iter()
                .find(|p| p.name == c.from.port() && p.direction == Direction::Out)
                .copied()
        });
        let target = to.and_then(|d| {
            d.ports
                .iter()
                .find(|p| p.name == c.to.port() && p.direction == Direction::In)
                .map(|p| (p.shape, p.rate.get()))
                .or_else(|| {
                    d.parameters
                        .iter()
                        .find(|p| p.name == c.to.port())
                        .map(|p| (PortShape::Signal, p.rate.get()))
                })
        });
        let (Some(source), Some((shape, t))) = (source, target) else {
            out.connections.push(c.clone());
            continue;
        };
        let s = source.rate.get();
        let word = if s != t && s % t == 0 {
            "hold"
        } else if s != t && t % s == 0 {
            "decimate"
        } else {
            out.connections.push(c.clone());
            continue;
        };
        let shape = match (source.shape, shape) {
            (PortShape::Signal, PortShape::Signal) => "signal".to_owned(),
            (PortShape::Vector(n), PortShape::Vector(m)) if n == m && n >= 1 => {
                format!("vector{n}")
            }
            _ => {
                out.connections.push(c.clone());
                continue;
            }
        };
        let name = format!("{}_d{t}", c.from.port());
        let address = c
            .from
            .instance()
            .child(&name)
            .map_err(|e| OracleError(format!("converter {name}: {e}")))?;
        if !made.contains(&(c.from.clone(), t)) {
            made.push((c.from.clone(), t));
            out.instances.push(crate::Instance {
                address: address.clone(),
                type_name: format!("core.{word}.d{s}.d{t}.{shape}.{}", kind_name(source.kind)?),
                parameters: Vec::new(),
                stream: None,
            });
            out.connections.push(crate::Connection {
                from: c.from.clone(),
                to: port_address(&address, "in")?,
                scale: 1.0,
            });
        }
        out.connections.push(crate::Connection {
            from: port_address(&address, "out")?,
            to: c.to.clone(),
            scale: c.scale,
        });
    }
    Ok(out)
}
