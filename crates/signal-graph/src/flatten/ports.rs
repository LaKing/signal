//! A module's ports as a client reads them ([`ports_of`]).

use std::collections::BTreeMap;

use signal_core::{Direction, InstanceAddress, ModuleDescriptor, PortAddress, PortShape, Registry};

use super::{Flattener, Local};
use crate::def::{CompositeDef, InstanceDef};
use crate::error::GraphError;

/// One port or parameter of a module as an instance of it shows it: a
/// primitive's declared port or parameter, or a composite's export with the
/// type of the inner port behind it ([`crate::ports_of`]).
#[derive(Clone, Debug, PartialEq)]
pub struct ModulePort {
    /// Its name: the port, parameter or export name.
    pub name: String,
    /// In or out; a parameter is in.
    pub direction: Direction,
    /// Whether it is a parameter.
    pub parameter: bool,
    /// Its shape; a parameter is a signal.
    pub shape: PortShape,
    /// Its rate divisor.
    pub rate: signal_core::RateDivisor,
    /// Its kind.
    pub kind: signal_core::PortKind,
    /// Its unit, if it declares one: a primitive's port or parameter
    /// descriptor's, or for an export the inner port's or parameter's
    /// behind it (the first in address order). Presentation only.
    pub unit: Option<String>,
    /// Its expected range, if it declares one: a primitive's port's or
    /// parameter's; for an export the inner port's or parameter's behind
    /// it (the first in address order), and for an exported parameter its
    /// own range where ADR 0042 gives it one. Presentation only.
    pub range: Option<signal_core::Range>,
}

/// The ports of `descriptor`'s type, in descriptor order: ports, then
/// parameters.
fn descriptor_ports(descriptor: &ModuleDescriptor) -> Vec<ModulePort> {
    let ports = descriptor.ports.iter().map(|p| ModulePort {
        name: p.name.to_owned(),
        direction: p.direction,
        parameter: false,
        shape: p.shape,
        rate: p.rate,
        kind: p.kind,
        unit: p.unit.map(str::to_owned),
        range: p.range,
    });
    let parameters = descriptor.parameters.iter().map(|p| ModulePort {
        name: p.name.to_owned(),
        direction: Direction::In,
        parameter: true,
        shape: PortShape::Signal,
        rate: p.rate,
        kind: p.kind,
        unit: p.unit.map(str::to_owned),
        range: Some(p.range),
    });
    ports.chain(parameters).collect()
}

/// See [`crate::ports_of`].
pub(crate) fn ports_of(
    module: &str,
    composites: &[CompositeDef],
    registry: &Registry,
) -> Result<Vec<ModulePort>, Vec<GraphError>> {
    if let Some(module_type) = registry.get(module) {
        return Ok(descriptor_ports(&module_type.descriptor));
    }
    let instance = InstanceDef {
        name: "module".to_owned(),
        module: module.to_owned(),
        ..InstanceDef::default()
    };
    let root = CompositeDef {
        instances: vec![instance],
        ..CompositeDef::default()
    };
    let mut library = BTreeMap::new();
    for def in composites {
        library.entry(def.name.as_str()).or_insert(def);
    }
    let mut flattener = Flattener {
        registry,
        composites: library,
        instances: BTreeMap::new(),
        connections: Vec::new(),
        errors: Vec::new(),
        warnings: Vec::new(),
        sleep: Vec::new(),
        sleep_declared: Vec::new(),
        made: 0,
        exceeded: None,
        scopes: Vec::new(),
    };
    let address: InstanceAddress = "/module".parse().map_err(|_| Vec::new())?;
    let Some(root_instance) = root.instances.first() else {
        return Err(Vec::new());
    };
    let local = flattener.instantiate(&address, root_instance, &mut vec![""]);
    let interface = match local {
        Some(Local::Composite(interface)) if flattener.errors.is_empty() => interface,
        _ => return Err(flattener.errors),
    };
    let port_of = |port: &PortAddress| {
        let descriptor = flattener.instances.get(&port.instance())?.descriptor;
        descriptor
            .ports
            .iter()
            .find(|p| p.name == port.port())
            .copied()
    };
    let parameter_of = |port: &PortAddress| {
        let descriptor = flattener.instances.get(&port.instance())?.descriptor;
        descriptor
            .parameters
            .iter()
            .find(|p| p.name == port.port())
            .copied()
    };
    let mut ports = Vec::new();
    for (name, targets) in &interface.inputs {
        // The first inner port (in address order) gives the type; an input
        // that fans out to ports of different types is the graph's to check
        // per connection.
        if let Some(port) = targets.first().and_then(port_of) {
            ports.push(ModulePort {
                name: name.clone(),
                direction: Direction::In,
                parameter: false,
                shape: port.shape,
                rate: port.rate,
                kind: port.kind,
                unit: port.unit.map(str::to_owned),
                range: port.range,
            });
        } else if let Some(parameter) = targets.first().and_then(parameter_of) {
            // An exported input onto an inner parameter is still an input.
            ports.push(ModulePort {
                name: name.clone(),
                direction: Direction::In,
                parameter: false,
                shape: PortShape::Signal,
                rate: parameter.rate,
                kind: parameter.kind,
                unit: parameter.unit.map(str::to_owned),
                range: Some(parameter.range),
            });
        }
    }
    for (name, from) in &interface.outputs {
        if let Some(port) = port_of(from) {
            ports.push(ModulePort {
                name: name.clone(),
                direction: Direction::Out,
                parameter: false,
                shape: port.shape,
                rate: port.rate,
                kind: port.kind,
                unit: port.unit.map(str::to_owned),
                range: port.range,
            });
        }
    }
    for (name, targets) in &interface.parameters {
        if let Some(parameter) = targets.first().and_then(parameter_of) {
            ports.push(ModulePort {
                name: name.clone(),
                direction: Direction::In,
                parameter: true,
                shape: PortShape::Signal,
                rate: parameter.rate,
                kind: parameter.kind,
                unit: parameter.unit.map(str::to_owned),
                // ADR 0042: the export's range as flattening gives it (its own, else its targets' intersection); without one, the first target's range.
                range: interface
                    .ranges
                    .get(name)
                    .copied()
                    .flatten()
                    .or(Some(parameter.range)),
            });
        }
    }
    ports.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(ports)
}
