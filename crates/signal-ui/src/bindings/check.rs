//! A panel's bindings checked against its project.

use signal_core::{Direction, PortAddress, PortShape};
use signal_project::{Diagnostic, Severity};

use super::scan::elements;
use super::targets::{Found, Scope, Targets, describe_port};
use super::{
    CONTROLS, Checked, Finding, PANEL_ELEMENT, SLOT_ELEMENT, Wants, control, pattern_control,
    playhead_attribute,
};

/// Checks the panel `text` of `file` (relative to the project folder)
/// against `targets`: a host panel, whose binds are absolute.
pub fn check(file: &str, text: &str, targets: &Targets<'_>) -> Checked {
    check_scoped(file, text, targets, Scope::Host)
}

/// Checks the panel `text` of `file` against `targets`, its binds read in
/// `scope` (ADR 0046 §3: a part's are relative to its slot).
pub fn check_scoped(file: &str, text: &str, targets: &Targets<'_>, scope: Scope<'_>) -> Checked {
    let mut findings = Vec::new();
    let mut controls = 0;
    let mut bindings = 0;
    let mut panel = false;
    let at = |offset: usize, severity, message: String| {
        Diagnostic::at(severity, file, text, offset, message)
    };
    for element in elements(text) {
        if element.name == PANEL_ELEMENT {
            panel = true;
            // ADR 0046 §2: a part names its slot; a host panel names none.
            let part = element.attribute("part");
            let value = part.and_then(|a| a.value.as_ref());
            let place = value.map_or(element.offset, |(_, at)| *at);
            match (scope, value) {
                (Scope::Host | Scope::Include { .. }, Some((value, _))) => findings.push(Finding {
                    control: None,
                    diagnostic: at(
                        place,
                        Severity::Error,
                        format!(
                            "part=\"{value}\" marks a slot's part, which lives in ui/parts/<slot>.html (ADR 0046); a host panel has none"
                        ),
                    ),
                }),
                (Scope::Template { name, .. }, found) => {
                    let wanted = crate::parts::template_marker(name);
                    if found.map(|(v, _)| v.as_str()) != Some(wanted.as_str()) {
                        findings.push(Finding {
                            control: None,
                            diagnostic: at(
                                place,
                                Severity::Error,
                                format!(
                                    "the part's marker does not name its template: ui/interfaces/{name}.html is the part of interface `{name}`, so its <{PANEL_ELEMENT}> needs part=\"{wanted}\""
                                ),
                            ),
                        });
                    }
                }
                (Scope::Part { key, .. }, found) => {
                    let wanted = crate::parts::marker(key);
                    if found.map(|(v, _)| v.as_str()) != Some(wanted.as_str()) {
                        findings.push(Finding {
                            control: None,
                            diagnostic: at(
                                place,
                                Severity::Error,
                                format!(
                                    "the part's marker does not name its slot: ui/parts/{key}.html is the part of `{wanted}`, so its <{PANEL_ELEMENT}> needs part=\"{wanted}\""
                                ),
                            ),
                        });
                    }
                }
                _ => {}
            }
            continue;
        }
        let index = controls;
        controls += 1;
        let mut finding = |offset: usize, severity, message: String| {
            findings.push(Finding {
                control: Some(index),
                diagnostic: at(offset, severity, message),
            });
        };
        if let Some(kind) = pattern_control(&element.name) {
            let name = &element.name;
            if let Some(bind) = element.attribute("bind") {
                finding(
                    bind.value.as_ref().map_or(element.offset, |(_, at)| *at),
                    Severity::Error,
                    format!(
                        "<{name}> takes no bind: it edits the `{kind}` pattern its `pattern` attribute names"
                    ),
                );
            }
            match element.attribute("pattern").and_then(|a| a.value.as_ref()) {
                None => finding(
                    element.offset,
                    Severity::Error,
                    format!(
                        "<{name}> has no pattern: it needs pattern=\"<name>\", a `{kind}` pattern of the project (patterns/<name>.toml)"
                    ),
                ),
                // ADR 0035 §10: an included panel's patterns are its project's.
                Some((pattern, at)) => match match scope {
                    Scope::Include { key, .. } => targets.panel.include_pattern_kind(key, pattern),
                    _ => targets.panel.pattern_kind(pattern),
                } {
                    None => finding(
                        *at,
                        Severity::Error,
                        format!(
                            "unknown pattern `{pattern}`: the project has no patterns/{pattern}.toml; <{name}> edits a `{kind}` pattern"
                        ),
                    ),
                    Some(found) if found != kind => finding(
                        *at,
                        Severity::Error,
                        format!(
                            "wrong kind: patterns/{pattern}.toml is a `{found}` pattern; <{name}> edits a `{kind}` pattern"
                        ),
                    ),
                    Some(_) => {}
                },
            }
            // The playhead (`position-bind`, `step-bind`): a signal output
            // of the plan, read through a scope stream; never written.
            let playhead = playhead_attribute(name);
            if let Some(attribute) = element.attribute(playhead) {
                let (value, value_at) = attribute
                    .value
                    .as_ref()
                    .map_or(("", element.offset), |(v, at)| (v.trim(), *at));
                let wants = "a signal output of the plan (its playhead is read, never written)";
                if value.is_empty() {
                    finding(
                        value_at,
                        Severity::Error,
                        format!("<{name}> {playhead} is empty: it needs {wants}"),
                    );
                } else {
                    bindings += 1;
                    match scope.parse(value) {
                        Err(error) => finding(value_at, Severity::Error, error),
                        Ok(port) => match targets.find_scoped(&port, scope) {
                            None => finding(value_at, Severity::Error, targets.unknown(&port)),
                            Some(Found::Refused(why)) => finding(value_at, Severity::Error, why),
                            Some(Found::Inactive(why)) => {
                                finding(
                                    value_at,
                                    Severity::Warning,
                                    format!("inactive: {port}: {why}"),
                                );
                            }
                            Some(Found::Port {
                                direction: Direction::Out,
                                shape: PortShape::Signal,
                                ..
                            }) => {}
                            Some(Found::Port {
                                direction,
                                shape,
                                sink,
                            }) => finding(
                                value_at,
                                Severity::Error,
                                format!(
                                    "wrong kind: {port} is {}; <{name}> {playhead} takes {wants}",
                                    describe_port(direction, shape, sink)
                                ),
                            ),
                            Some(Found::Parameter { .. }) => finding(
                                value_at,
                                Severity::Error,
                                format!(
                                    "wrong kind: {port} is a parameter; <{name}> {playhead} takes {wants}"
                                ),
                            ),
                        },
                    }
                }
            }
            // The piano roll's keys (ADR 0039): `audition` names the event
            // input its live notes go to, or `none`; checked when given.
            if name == "signal-piano-roll"
                && let Some(attribute) = element.attribute("audition")
            {
                let (value, value_at) = attribute
                    .value
                    .as_ref()
                    .map_or(("", element.offset), |(v, at)| (v.trim(), *at));
                let wants = "a sequencer's `audition` input of the plan (std.note_seq), or none";
                if value.is_empty() {
                    finding(
                        value_at,
                        Severity::Error,
                        format!("<{name}> audition is empty: it needs {wants}"),
                    );
                } else if value != "none" {
                    match scope.parse(value) {
                        Err(error) => finding(value_at, Severity::Error, error),
                        Ok(port) => match targets.find_scoped(&port, scope) {
                            None => finding(value_at, Severity::Error, targets.unknown(&port)),
                            Some(Found::Refused(why)) => finding(value_at, Severity::Error, why),
                            Some(Found::Inactive(why)) => {
                                finding(
                                    value_at,
                                    Severity::Warning,
                                    format!("inactive: {port}: {why}"),
                                );
                            }
                            Some(Found::Port {
                                direction: Direction::In,
                                shape: PortShape::Events,
                                ..
                            }) if port.port() == "audition" => {}
                            Some(Found::Port {
                                direction: Direction::In,
                                shape: PortShape::Events,
                                ..
                            }) => finding(
                                value_at,
                                Severity::Error,
                                format!(
                                    "wrong kind: {port} is an event input but no `audition`; <{name}> audition takes {wants}"
                                ),
                            ),
                            Some(Found::Port {
                                direction,
                                shape,
                                sink,
                            }) => finding(
                                value_at,
                                Severity::Error,
                                format!(
                                    "wrong kind: {port} is {}; <{name}> audition takes {wants}",
                                    describe_port(direction, shape, sink)
                                ),
                            ),
                            Some(Found::Parameter { .. }) => finding(
                                value_at,
                                Severity::Error,
                                format!(
                                    "wrong kind: {port} is a parameter; <{name}> audition takes {wants}"
                                ),
                            ),
                        },
                    }
                }
            }
            continue;
        }
        // ADR 0037 §7: the slot card binds a top-level slot, loaded or not.
        if element.name == SLOT_ELEMENT {
            let bind = element.attribute("bind").and_then(|a| a.value.as_ref());
            if let Scope::Part { .. } = scope {
                finding(
                    bind.map_or(element.offset, |(_, at)| *at),
                    Severity::Error,
                    format!(
                        "<{SLOT_ELEMENT}> binds a top-level slot from the host's panel; a part holds no slot card"
                    ),
                );
                continue;
            }
            match bind {
                None => finding(
                    element.offset,
                    Severity::Error,
                    format!(
                        "<{SLOT_ELEMENT}> has no bind: it needs a slot of the project, bind=\"/<slot>\""
                    ),
                ),
                Some((value, at)) => {
                    bindings += 1;
                    let name = value.trim().strip_prefix('/').unwrap_or("");
                    if !targets.panel.is_slot(name) {
                        finding(
                            *at,
                            Severity::Error,
                            format!(
                                "<{SLOT_ELEMENT}> binds a slot of the project (/<slot>); `{value}` is none"
                            ),
                        );
                    }
                }
            }
            continue;
        }
        let Some((wants, least, most)) = control(&element.name) else {
            finding(
                element.offset,
                Severity::Error,
                format!(
                    "unknown control <{}>; the controls are {CONTROLS}",
                    element.name
                ),
            );
            continue;
        };
        let name = &element.name;
        // The Setup's input has no port: `source="input"` meters it by channel.
        if wants == Wants::SinkInput
            && element
                .attribute("source")
                .and_then(|a| a.value.as_ref())
                .is_some_and(|(v, _)| v == "input")
        {
            continue;
        }
        let Some(bind) = element.attribute("bind") else {
            let severity = if wants == Wants::Controls {
                Severity::Warning
            } else {
                Severity::Error
            };
            let message = if wants == Wants::Controls {
                format!("<{name}> has no bind: it edits only its own value, nothing in the project")
            } else {
                format!("<{name}> has no bind: it needs {}", wants.text())
            };
            finding(element.offset, severity, message);
            continue;
        };
        let addresses = element.addresses();
        let value_at = bind.value.as_ref().map_or(element.offset, |(_, at)| *at);
        if addresses.len() < least || addresses.len() > most {
            let wanted = match (least, most) {
                (1, 1) => "one address".to_owned(),
                (2, 2) => "two addresses (x and y)".to_owned(),
                (l, m) => format!("{l} to {m} addresses"),
            };
            finding(
                value_at,
                Severity::Error,
                format!("<{name}> binds {wanted}; bind has {}", addresses.len()),
            );
            continue;
        }
        let mut ranges = Vec::new();
        for (address, offset) in addresses {
            bindings += 1;
            let port: PortAddress = match scope.parse(address) {
                Ok(port) => port,
                Err(error) => {
                    finding(offset, Severity::Error, error);
                    continue;
                }
            };
            let wrong = |what: String| {
                format!(
                    "wrong kind: {port} is {what}; <{name}> binds {}",
                    wants.text()
                )
            };
            match (targets.find_scoped(&port, scope), wants) {
                (None, _) => finding(offset, Severity::Error, targets.unknown(&port)),
                (Some(Found::Refused(why)), _) => finding(offset, Severity::Error, why),
                (Some(Found::Inactive(why)), _) => {
                    finding(
                        offset,
                        Severity::Warning,
                        format!("inactive: {port}: {why}"),
                    );
                }
                (
                    Some(Found::Parameter { min, max, control }),
                    Wants::Controls | Wants::Parameters,
                ) if control || wants == Wants::Parameters => {
                    ranges.push((min, max));
                }
                (Some(Found::Parameter { .. }), Wants::Controls) => {
                    let composite = port
                        .instance()
                        .segments()
                        .next()
                        .map(|s| format!("/{s}"))
                        .unwrap_or_default();
                    finding(
                        offset,
                        Severity::Error,
                        format!(
                            "not editable: {port} is a parameter inside the composite \
                             {composite}, which `commit` cannot write; <{name}> binds a control \
                             (a top-level parameter, /<instance>.<parameter>): export it from \
                             the composite, or show it with <signal-value>"
                        ),
                    );
                }
                (Some(Found::Parameter { .. }), _) => {
                    finding(offset, Severity::Error, wrong("a parameter".to_owned()));
                }
                (
                    Some(Found::Port {
                        direction,
                        shape,
                        sink,
                    }),
                    wants,
                ) => {
                    let fits = match wants {
                        Wants::Controls | Wants::Parameters => false,
                        Wants::EventInput => {
                            direction == Direction::In && shape == PortShape::Events
                        }
                        Wants::SinkInput => {
                            direction == Direction::In && shape == PortShape::Signal && sink
                        }
                        Wants::SignalPorts => shape == PortShape::Signal,
                        Wants::VectorOutputs => {
                            direction == Direction::Out && matches!(shape, PortShape::Vector(_))
                        }
                    };
                    // ADR 0035 §3, §10: an include's sink plays as its tap in the host, so its meter
                    // shows nothing here; its own project is right, so only a warning.
                    let tapped = matches!(scope, Scope::Include { .. })
                        && wants == Wants::SinkInput
                        && direction == Direction::In
                        && shape == PortShape::Signal;
                    if tapped {
                        finding(
                            offset,
                            Severity::Warning,
                            format!(
                                "{port} is the include's sink, which plays as a tap in the host: <{name}> shows nothing here"
                            ),
                        );
                    } else if !fits {
                        finding(
                            offset,
                            Severity::Error,
                            wrong(describe_port(direction, shape, sink)),
                        );
                    }
                }
            }
        }
        // A log taper needs 0 < min < max, else the control is linear.
        if let Some(taper) = element.attribute("taper")
            && taper.value.as_ref().is_some_and(|(v, _)| v == "log")
        {
            let number = |key: &str| {
                element
                    .attribute(key)
                    .and_then(|a| a.value.as_ref())
                    .and_then(|(v, _)| v.trim().parse::<f64>().ok())
            };
            for (min, max) in &ranges {
                let (min, max) = (number("min").unwrap_or(*min), number("max").unwrap_or(*max));
                if !(min > 0.0 && min < max) {
                    let offset = taper.value.as_ref().map_or(element.offset, |(_, at)| *at);
                    finding(
                        offset,
                        Severity::Warning,
                        format!(
                            "taper=\"log\" needs 0 < min < max (here {min} to {max}); \
                             the control is linear"
                        ),
                    );
                    break;
                }
            }
        }
    }
    if !panel {
        let (severity, message) = match scope {
            Scope::Host | Scope::Include { .. } => (
                Severity::Warning,
                format!(
                    "no <{PANEL_ELEMENT}>: nothing connects this page's controls to the project"
                ),
            ),
            Scope::Part { key, .. } => (
                Severity::Error,
                format!(
                    "no <{PANEL_ELEMENT} part=\"{}\">: a slot's part is one panel element naming its slot",
                    crate::parts::marker(key)
                ),
            ),
            Scope::Template { name, .. } => (
                Severity::Error,
                format!(
                    "no <{PANEL_ELEMENT} part=\"{}\">: a template's part is one panel element naming its template",
                    crate::parts::template_marker(name)
                ),
            ),
        };
        findings.push(Finding {
            control: None,
            diagnostic: at(0, severity, message),
        });
    }
    // ADR 0047 §2: the plate's geometry.
    findings.extend(crate::plate::findings(file, text));
    Checked {
        file: file.to_owned(),
        controls,
        bindings,
        findings,
    }
}
