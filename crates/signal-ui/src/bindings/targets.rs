//! What a binding can name in a project, and what it reaches.

use signal_core::{Direction, PortAddress, PortShape, SinkKind};
use signal_graph::ExecutionPlan;

use crate::panel::Panel;

/// What the check binds against: the plan and the parameter panel's controls.
pub struct Targets<'a> {
    /// The plan.
    pub plan: &'a ExecutionPlan,
    /// The project's controls (top-level parameters).
    pub panel: &'a Panel,
}

/// How an address resolves.
pub(super) enum Found {
    /// A control or plan parameter, with its range; `control` when
    /// `commit` can write it (a top-level parameter).
    Parameter { min: f64, max: f64, control: bool },
    /// A port of the plan.
    Port {
        direction: Direction,
        shape: PortShape,
        sink: bool,
    },
    /// ADR 0037 §7: a slot's port that reaches nothing now (the slot empty,
    /// the port unmatched): the binding is inactive, and why.
    Inactive(String),
    /// ADR 0046 §3: an address a part may not bind, and why (an error).
    Refused(String),
}

/// Where a panel's binds are read (ADR 0046 §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope<'a> {
    /// A host panel (`ui/main.html`, …): absolute addresses only.
    Host,
    /// The part `key` of a slot, rendered at `root` (`/synth`, `/rack1/fx`):
    /// relative addresses only.
    Part {
        /// `synth`, `rack.fx`.
        key: &'a str,
        /// `/synth`, `/rack1/fx`.
        root: &'a str,
    },
    /// ADR 0035 §10: the panel of the project the top-level instance `key`
    /// includes, rendered rooted at `root` (`/studio`): its binds as written
    /// in its own project (`/<instance>.<port>`), each prefixed with `root`.
    Include {
        /// `studio`.
        key: &'a str,
        /// `/studio`.
        root: &'a str,
    },
    /// ADR 0046 §9: project template `name`'s part
    /// (`ui/interfaces/<name>.html`), rendered for the slot of part key
    /// `key` at `root`: only `.<name>` binds of the slot's interface.
    Template {
        /// The template, `voice`.
        name: &'a str,
        /// The slot's part key it is checked for.
        key: &'a str,
        /// `/synth`.
        root: &'a str,
    },
}

impl Scope<'_> {
    /// `address` as written in a panel of this scope, as the absolute
    /// address it binds; else why not (an error).
    pub(super) fn parse(&self, address: &str) -> Result<PortAddress, String> {
        let absolute = match self {
            Scope::Host => {
                if address.starts_with('.') {
                    return Err(format!(
                        "`{address}` is a relative bind, which only a slot's part (ui/parts/<slot>.html, ADR 0046) takes: here bind /<instance>.<port>"
                    ));
                }
                address.to_owned()
            }
            Scope::Part { root, .. } | Scope::Template { root, .. } => {
                crate::parts::root_address(address, root)?
            }
            Scope::Include { key, root } => {
                if !address.starts_with('/') {
                    return Err(format!(
                        "`{address}` is not bound as `{key}`'s own panel binds: /<instance>.<port> in that project, which the host roots at {root}"
                    ));
                }
                format!("{root}{address}")
            }
        };
        absolute
            .parse()
            .map_err(|error| format!("'{address}' is not a port address: {error}"))
    }
}

impl Targets<'_> {
    /// What `port` (already rooted) names in `scope`: in a part, `.<name>`
    /// must be of the slot's interface (an error otherwise), and an address
    /// with nothing behind it now is inactive, never unknown (ADR 0046 §3).
    pub(super) fn find_scoped(&self, port: &PortAddress, scope: Scope<'_>) -> Option<Found> {
        let (key, root) = match scope {
            Scope::Host => return self.find(port),
            // A parameter an export reaches, or none, is no control of the host.
            Scope::Include { .. } => return self.find(port),
            Scope::Part { key, root } => (key, root),
            Scope::Template { name, key, root } => {
                if port.instance().as_str() != root {
                    return Some(Found::Refused(format!(
                        "a template's part binds only the interface (.<name>): {port} lies inside one slot's content; bind it in that slot's own part (Make part own), template `{name}`"
                    )));
                }
                (key, root)
            }
        };
        let found = self.find(port);
        if port.instance().as_str() == root {
            let slot = crate::parts::slot_of(key);
            let name = port.port();
            let listed = self
                .panel
                .slot_interface(&slot)
                .is_some_and(|names| names.iter().any(|n| n == name));
            if !listed {
                return Some(Found::Refused(format!(
                    "not in {}'s interface: `.{name}`; add it with Edit interface, or bind it inside the content (/<path>.<port>)",
                    crate::parts::marker(key)
                )));
            }
            return Some(found.unwrap_or_else(|| {
                Found::Inactive(format!(
                    "{root} is empty, or `{name}` reaches nothing in its content"
                ))
            }));
        }
        Some(found.unwrap_or_else(|| Found::Inactive(format!("not in {root}'s current content"))))
    }

    pub(super) fn find(&self, port: &PortAddress) -> Option<Found> {
        // ADR 0037 §7: a slot's port is translated through its match.
        match self.panel.slot_port(&port.to_string()) {
            // The plan port behind, never translated again (it may be spelt
            // as the slot port itself: a primitive matched by name).
            Some(crate::panel::SlotPort::Port(behind)) => self.find_planned(behind),
            Some(crate::panel::SlotPort::Inactive(why)) => Some(Found::Inactive(why.clone())),
            None => self.find_planned(port),
        }
    }

    /// What `port` names among the controls and the plan, as written.
    fn find_planned(&self, port: &PortAddress) -> Option<Found> {
        let instance = port.instance();
        // A top-level instance's, or (ADR 0046 §4) an own inside's
        // instance's (`/synth/vcf`): the panel has only those.
        if let Some(name) = instance.as_str().strip_prefix('/')
            && let Some(target) = self.panel.target(name, port.port())
        {
            return Some(Found::Parameter {
                min: target.min,
                max: target.max,
                control: true,
            });
        }
        let planned = self.plan.instances.iter().find(|i| i.address == instance)?;
        let descriptor = &planned.descriptor;
        if let Some(p) = descriptor.parameters.iter().find(|p| p.name == port.port()) {
            return Some(Found::Parameter {
                min: p.range.min,
                max: p.range.max,
                control: false,
            });
        }
        descriptor
            .ports
            .iter()
            .find(|p| p.name == port.port())
            .map(|p| Found::Port {
                direction: p.direction,
                shape: p.shape,
                sink: descriptor.sink == Some(SinkKind::Audio),
            })
    }

    /// Why `port` names nothing: what its instance is and has.
    pub(super) fn unknown(&self, port: &PortAddress) -> String {
        let instance = port.instance();
        let text = instance.as_str();
        let top = text.strip_prefix('/').filter(|n| !n.contains('/'));
        let mut names: Vec<String> = Vec::new();
        if let Some(view) = top.and_then(|name| {
            self.panel
                .view(&Default::default())
                .into_iter()
                .find(|v| v.name == name)
        }) {
            names.extend(view.parameters.into_iter().map(|p| p.name));
        }
        if let Some(planned) = self.plan.instances.iter().find(|i| i.address == instance) {
            let descriptor = &planned.descriptor;
            for name in descriptor
                .ports
                .iter()
                .map(|p| p.name)
                .chain(descriptor.parameters.iter().map(|p| p.name))
            {
                if !names.iter().any(|n| n == name) {
                    names.push(name.to_owned());
                }
            }
        }
        if !names.is_empty() {
            return format!("unknown port {port}: {text} has {}", names.join(", "));
        }
        let prefix = format!("{text}/");
        if self
            .plan
            .instances
            .iter()
            .any(|i| i.address.as_str().starts_with(&prefix))
        {
            return format!(
                "unknown port {port}: {text} is a composite; bind one of its parameters, or a \
                 port of a primitive inside it ({text}/…)"
            );
        }
        format!("unknown port {port}: the plan has no instance {text}")
    }
}

pub(super) fn describe_port(direction: Direction, shape: PortShape, sink: bool) -> String {
    let shape = match shape {
        PortShape::Signal => "signal",
        PortShape::Events => "event",
        PortShape::Vector(_) => "vector",
        _ => "other",
    };
    let direction = match direction {
        Direction::In => "input",
        Direction::Out => "output",
    };
    let sink = if sink { " of the audio sink" } else { "" };
    format!("a {shape} {direction}{sink}")
}
