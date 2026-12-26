//! One definition's slots resolved ([`resolve_def`]).

use std::collections::{BTreeMap, BTreeSet};

use signal_graph::CompositeDef;

use super::contents::{Resolved, Vanished};
use super::generate::{
    check_roles, content_is_module, content_spans_of, exports, generate, poly_name,
};
use super::interface::{AutoEnd, Field, Interface, Role, Voice, kind_name};
use super::types::{Level, Ports, Typed, shape_text, split};
use super::{Match, SlotResolution, SlotVoices};
use crate::locate::{DefSpans, SlotEnd};
use crate::model::MapValue;

/// Resolves the slots of the definition `def` (named `name`, `""` for the
/// root) against the definitions `defs`.
pub(super) fn resolve_def(
    def: &CompositeDef,
    spans: &DefSpans,
    defs: &[CompositeDef],
    ports: &mut Ports<'_>,
    name: &str,
    vanished: &Vanished,
) -> Resolved {
    let file = spans.file;
    let mut out = Resolved {
        def: def.clone(),
        spans: spans.clone(),
        resolutions: Vec::new(),
        errors: Vec::new(),
        warnings: Vec::new(),
        vanished: Vec::new(),
        generated: Vec::new(),
    };
    let declared: BTreeMap<&str, &Interface> = spans
        .contents
        .iter()
        .filter_map(|(n, c)| Some((n.as_str(), c.slot.as_ref()?.interface.as_ref()?)))
        .collect();
    let modules: BTreeMap<&str, &str> = def
        .instances
        .iter()
        .map(|i| (i.name.as_str(), i.module.as_str()))
        .collect();
    // ADR 0045 §2–3: the auto ports typed by their connections; from here
    // on every slot's interface is its effective one.
    let level = Level {
        declared: &declared,
        spans,
        modules: &modules,
        defs,
        name,
    };
    let inferred = level.infer(ports);
    let interfaces: BTreeMap<&str, &Interface> = inferred
        .interfaces
        .iter()
        .map(|(n, i)| (n.as_str(), i))
        .collect();
    // The type of a written endpoint: a module's port, or a slot's port as
    // its interface types it; `None` for an auto port that no end typed
    // (ADR 0045 §2: no known end).
    let typed_of = |endpoint: &str, ports: &mut Ports<'_>| -> Option<Typed> {
        let (instance, port) = split(endpoint)?;
        if let Some(interface) = interfaces.get(instance) {
            let p = interface.port(port)?;
            if p.auto.is_some() && !inferred.known(instance, port) {
                return None;
            }
            return Some(Typed {
                output: p.role == Role::Output,
                shape: p.shape,
                rate: p.rate,
                kind: p.kind,
            });
        }
        let module = modules.get(instance)?;
        let p = ports.of(module, defs)?.iter().find(|p| p.name == port)?;
        Some(Typed {
            output: p.direction == signal_core::Direction::Out,
            shape: p.shape,
            rate: p.rate.get(),
            kind: p.kind,
        })
    };

    // One error per wire when both its ends are slot ports: a shape or rate
    // error found from an output's side is reported only when the input's
    // side reported none on that wire (by its index).
    let mut input_reported: BTreeSet<usize> = BTreeSet::new();
    let mut output_side: Vec<(usize, (usize, usize, String))> = Vec::new();

    // Per slot: its matched names (slot port → content name), and whether
    // it is loaded.
    let mut renames: BTreeMap<&str, (bool, BTreeMap<String, String>)> = BTreeMap::new();
    // The `each` ports of the slots with voices (ADR 0044 §2).
    let mut fed: BTreeSet<(String, String)> = BTreeSet::new();
    for (slot_name, content) in &spans.contents {
        let Some(slot) = &content.slot else {
            continue;
        };
        // ADR 0051 §5, §10: a slot loading a module with `seed` is a scope
        // root, the run's seed (`"run"`) or its own.
        let scope_seed = if content.inherit_seed.is_some() {
            Some(None)
        } else {
            content
                .seed
                .clone()
                .filter(|_| {
                    slot.load
                        .as_ref()
                        .is_some_and(|(load, _)| !crate::is_project_path(load))
                })
                .map(|(seed, _)| Some(seed))
        };
        let Some(interface) = interfaces.get(slot_name.as_str()).copied() else {
            // Its interface did not resolve (reported): nothing of it plans.
            renames.insert(slot_name, (false, BTreeMap::new()));
            continue;
        };
        let instance_spans = spans.instances.get(slot_name);
        let load_at = slot.load.as_ref().map_or(slot.span.start, |(_, s)| s.start);
        let slot_text = if name.is_empty() {
            format!("/{slot_name}")
        } else {
            format!("{name}/{slot_name}")
        };
        let mut resolution = SlotResolution {
            slot: slot_text.clone(),
            interface: interface.clone(),
            load: slot.load.as_ref().map(|(l, _)| l.clone()),
            matches: Vec::new(),
            dropped: Vec::new(),
            unheard: Vec::new(),
            voices: None,
        };
        let poly = slot
            .voices
            .as_ref()
            .map(|(voices, span)| (*voices, span.start));
        if poly.is_some() {
            fed.extend(
                interface
                    .ports
                    .iter()
                    .filter(|p| p.voice == Some(Voice::Each) && p.role == Role::Input)
                    .map(|p| (slot_name.clone(), p.name.clone())),
            );
        }
        if let Some((voices, _)) = poly {
            resolution.voices = Some(SlotVoices {
                count: voices.count,
                legato: voices.legato,
                sleep: voices.sleep,
                definition: poly_name(name, slot_name),
                voices: Vec::new(),
            });
        }
        check_roles(&mut out, file, &slot_text, interface, poly, load_at);

        // Values set on the slot name its interface parameters.
        if let Some(instance_spans) = instance_spans {
            for (key, (key_span, _)) in &instance_spans.parameters {
                if interface
                    .port(key)
                    .is_none_or(|p| p.role != Role::Parameter)
                {
                    out.errors.push((
                        file,
                        key_span.start,
                        format!("{slot_text}: `{key}` is not a parameter of the slot's interface"),
                    ));
                }
            }
        }

        // The host's wires on the slot, checked against its interface.
        for (index, connection) in spans.connections.iter().enumerate() {
            for (side, (text, span)) in [(true, &connection.from), (false, &connection.to)] {
                let Some((instance, port)) = split(text) else {
                    continue;
                };
                if instance != slot_name {
                    continue;
                }
                let Some(declared) = interface.port(port) else {
                    out.errors.push((
                        file,
                        span.start,
                        format!(
                            "{slot_text}: `{port}` is not a port of the slot's interface{}",
                            interface
                                .from
                                .as_ref()
                                .map_or(String::new(), |f| format!(" (from `{f}`)"))
                        ),
                    ));
                    continue;
                };
                if poly.is_some() && declared.voice == Some(Voice::Each) {
                    out.errors.push((
                        file,
                        span.start,
                        format!(
                            "{slot_text}: `{port}` is fed by the slot's allocator (`voice = \"each\"`, ADR 0044 §2); the host cannot wire it"
                        ),
                    ));
                    continue;
                }
                let wrong = if side {
                    declared.role != Role::Output
                } else {
                    declared.role == Role::Output
                };
                if wrong {
                    out.errors.push((
                        file,
                        span.start,
                        format!(
                            "{slot_text}: `{port}` is an {} of the slot's interface; a wire's `{}` must name an {}",
                            if declared.role == Role::Output { "output" } else { "input" },
                            if side { "from" } else { "to" },
                            if side { "output" } else { "input or a parameter" },
                        ),
                    ));
                    continue;
                }
                let other = if side {
                    &connection.to.0
                } else {
                    &connection.from.0
                };
                let Some(other_type) = typed_of(other, ports) else {
                    // The graph reports an unknown other end.
                    continue;
                };
                // ADR 0045 §4: a pinned field (every field of a typed
                // port) is checked against every end; an inferred one is
                // judged at the wire by the graph, or among the ends.
                let mut report = |message: String| {
                    if side {
                        output_side.push((index, (file, span.start, message)));
                    } else {
                        input_reported.insert(index);
                        out.errors.push((file, span.start, message));
                    }
                };
                if declared.pinned(Field::Shape)
                    && other_type.shape != declared.shape
                    && declared.role != Role::Parameter
                {
                    report(format!(
                        "{slot_text}: `{port}` is declared {} on the slot's interface; `{other}` is {}",
                        shape_text(declared.shape),
                        shape_text(other_type.shape)
                    ));
                } else if declared.pinned(Field::Rate)
                    && other_type.rate != declared.rate
                    && declared.role != Role::Parameter
                {
                    report(format!(
                        "{slot_text}: `{port}` is declared at rate divisor {} on the slot's interface; `{other}` runs at {}",
                        declared.rate, other_type.rate
                    ));
                } else if declared.pinned(Field::Kind) && !other_type.kind.matches(declared.kind) {
                    out.warnings.push((
                        file,
                        span.start,
                        format!(
                            "{slot_text}: kind mismatch: `{port}` is declared {} on the slot's interface; `{other}` is {}",
                            kind_name(declared.kind),
                            kind_name(other_type.kind)
                        ),
                    ));
                }
                let _ = other_type.output;
            }
        }

        let Some(module) = modules.get(slot_name.as_str()).copied() else {
            // Empty: valid and silent (ADR 0037 §5).
            renames.insert(slot_name, (false, BTreeMap::new()));
            out.resolutions.push(resolution);
            continue;
        };
        let load_text = slot
            .load
            .as_ref()
            .map_or("", |(l, _)| l.as_str())
            .to_owned();
        if poly.is_some() && !content_is_module(content_spans_of(spans, slot_name)) {
            out.errors.push((
                file,
                load_at,
                format!(
                    "{slot_text}: a slot with `voices` loads a module, not a project (ADR 0044 §1): its copies would draw identical streams"
                ),
            ));
            renames.insert(slot_name, (false, BTreeMap::new()));
            continue;
        }
        let Some(content) = ports.of(module, defs).cloned() else {
            out.errors.push((
                file,
                load_at,
                format!("{slot_text}: `{load_text}` does not resolve to a module with ports"),
            ));
            renames.insert(slot_name, (false, BTreeMap::new()));
            continue;
        };

        // `map` keys name slot ports; values name content ports.
        let mut map: BTreeMap<&str, (&MapValue, usize)> = BTreeMap::new();
        for (key, key_span, value, value_span) in &slot.map {
            if interface.port(key).is_none() {
                out.errors.push((
                    file,
                    key_span.start,
                    format!("{slot_text}: `map` key `{key}` is not a port or parameter of the slot's interface"),
                ));
                continue;
            }
            if poly.is_some()
                && interface
                    .port(key)
                    .is_some_and(|p| p.voice == Some(Voice::Alloc))
            {
                out.errors.push((
                    file,
                    key_span.start,
                    format!(
                        "{slot_text}: `{key}` feeds the slot's allocator; it has no content port"
                    ),
                ));
                continue;
            }
            if let MapValue::Name(target) = value
                && !content.iter().any(|c| c.name == *target)
            {
                out.errors.push((
                    file,
                    value_span.start,
                    format!("{slot_text}: `map` value `{target}`: `{load_text}` has no port or parameter `{target}`"),
                ));
                continue;
            }
            map.insert(key.as_str(), (value, value_span.start));
        }

        let mut matched: BTreeMap<String, String> = BTreeMap::new();
        let mut taken_inputs: BTreeMap<String, String> = BTreeMap::new();
        for port in &interface.ports {
            if poly.is_some() && port.voice == Some(Voice::Alloc) {
                resolution.matches.push(Match {
                    port: port.name.clone(),
                    role: port.role,
                    content: None,
                    reason: Some("it feeds the slot's allocator".to_owned()),
                });
                continue;
            }
            let (candidate, at) = match map.get(port.name.as_str()) {
                Some((MapValue::Unmatched, _)) => {
                    resolution.matches.push(Match {
                        port: port.name.clone(),
                        role: port.role,
                        content: None,
                        reason: Some("`map` sets it to false".to_owned()),
                    });
                    continue;
                }
                Some((MapValue::Name(target), at)) => (target.clone(), *at),
                None => (port.name.clone(), load_at),
            };
            let Some(found) = content.iter().find(|c| c.name == candidate) else {
                resolution.matches.push(Match {
                    port: port.name.clone(),
                    role: port.role,
                    content: None,
                    reason: Some(format!("`{load_text}` has no `{candidate}`")),
                });
                continue;
            };
            let found_role = if found.parameter {
                Role::Parameter
            } else if found.direction == signal_core::Direction::Out {
                Role::Output
            } else {
                Role::Input
            };
            let role_word = |role: Role| match role {
                Role::Input => "an input",
                Role::Output => "an output",
                Role::Parameter => "a parameter",
            };
            let problem = if found_role != port.role {
                Some(format!(
                    "`{load_text}`'s `{candidate}` is {}; the slot's interface declares `{}` {}",
                    role_word(found_role),
                    port.name,
                    role_word(port.role)
                ))
            } else if port.role != Role::Parameter
                && port.pinned(Field::Shape)
                && found.shape != port.shape
            {
                Some(format!(
                    "`{load_text}` {} `{candidate}` is {}; the slot's interface declares `{}` {}",
                    if port.role == Role::Output {
                        "output"
                    } else {
                        "input"
                    },
                    shape_text(found.shape),
                    port.name,
                    shape_text(port.shape)
                ))
            } else if port.role != Role::Parameter
                && port.pinned(Field::Rate)
                && found.rate.get() != port.rate
            {
                Some(format!(
                    "`{load_text}` `{candidate}` runs at rate divisor {}; the slot's interface declares `{}` at {}",
                    found.rate.get(),
                    port.name,
                    port.rate
                ))
            } else {
                None
            };
            if let Some(problem) = problem {
                out.errors
                    .push((file, at, format!("{slot_text}: {problem}")));
                resolution.matches.push(Match {
                    port: port.name.clone(),
                    role: port.role,
                    content: None,
                    reason: Some(problem),
                });
                continue;
            }
            if port.role != Role::Output {
                // One export, two meanings: two slot inputs onto one.
                if let Some(other) = taken_inputs.insert(candidate.clone(), port.name.clone()) {
                    out.errors.push((
                        file,
                        at,
                        format!(
                            "{slot_text}: `{other}` and `{}` both match `{load_text}`'s `{candidate}`; an input or parameter of the content takes one",
                            port.name
                        ),
                    ));
                    continue;
                }
            }
            if port.pinned(Field::Kind) && !found.kind.matches(port.kind) {
                out.warnings.push((
                    file,
                    at,
                    format!(
                        "{slot_text}: kind mismatch: `{load_text}`'s `{candidate}` is {}; the slot's interface declares `{}` {}",
                        kind_name(found.kind),
                        port.name,
                        kind_name(port.kind)
                    ),
                ));
            }
            resolution.matches.push(Match {
                port: port.name.clone(),
                role: port.role,
                content: Some(candidate.clone()),
                reason: None,
            });
            matched.insert(port.name.clone(), candidate);
        }

        let heard: Vec<&String> = interface
            .ports
            .iter()
            .filter(|p| p.role == Role::Output)
            .filter_map(|p| matched.get(&p.name))
            .collect();
        resolution.unheard = content
            .iter()
            .filter(|c| !c.parameter && c.direction == signal_core::Direction::Out)
            .filter(|c| !heard.contains(&&c.name))
            .map(|c| c.name.clone())
            .collect();

        if matched.is_empty() {
            out.warnings.push((
                file,
                load_at,
                format!("{slot_text}: `{load_text}` matches none of the slot's ports"),
            ));
        } else {
            // A wired slot port left unmatched beside an unmatched content
            // port of its direction: perhaps a `map` is missing.
            let used: Vec<&String> = matched.values().collect();
            for port in &interface.ports {
                if matched.contains_key(&port.name)
                    || map.contains_key(port.name.as_str())
                    || (poly.is_some() && port.voice == Some(Voice::Alloc))
                {
                    continue;
                }
                let wired = spans.connections.iter().any(|c| {
                    [&c.from.0, &c.to.0]
                        .iter()
                        .any(|e| split(e) == Some((slot_name.as_str(), port.name.as_str())))
                });
                if !wired {
                    continue;
                }
                let suggestion = content.iter().find(|c| {
                    let role = if c.parameter {
                        Role::Parameter
                    } else if c.direction == signal_core::Direction::Out {
                        Role::Output
                    } else {
                        Role::Input
                    };
                    role == port.role && c.kind == port.kind && !used.contains(&&c.name)
                });
                if let Some(suggestion) = suggestion {
                    out.warnings.push((
                        file,
                        load_at,
                        format!(
                            "{slot_text}: `{}` is wired but `{load_text}` has no `{}`; did you mean `map = {{ {} = \"{}\" }}`?",
                            port.name, port.name, port.name, suggestion.name
                        ),
                    ));
                }
            }
        }

        // The instance's values: interface parameters renamed to the
        // content's, then `set` (a module's own parameters outside the
        // interface; a project's `set` is applied to its copy).
        if let Some(instance) = out.def.instances.iter_mut().find(|i| i.name == *slot_name) {
            let written = std::mem::take(&mut instance.parameters);
            for (key, value) in written {
                if let Some(target) = matched.get(&key) {
                    instance.parameters.insert(target.clone(), value);
                }
            }
            if content_is_module(content_spans_of(spans, slot_name)) {
                for (key, span, value) in &spans.contents[slot_name.as_str()].set {
                    let known = content.iter().any(|c| c.parameter && c.name == *key);
                    if !known {
                        out.errors.push((
                            file,
                            span.start,
                            format!("{slot_text}: `set` key `{key}`: `{load_text}` has no parameter `{key}`"),
                        ));
                    } else if matched.values().any(|v| v == key) {
                        out.errors.push((
                            file,
                            span.start,
                            format!("{slot_text}: `set` key `{key}` is a parameter of the slot's interface; set it by its name there"),
                        ));
                    } else {
                        instance.parameters.insert(key.clone(), *value);
                    }
                }
            }
        }
        // ADR 0051 §5: a scope root inheriting the run's seed, so what it
        // holds draws the streams it drew at the level above.
        if let Some(seed) = scope_seed
            && let Some(instance) = out.def.instances.iter_mut().find(|i| i.name == *slot_name)
        {
            instance.scope = Some(signal_graph::ScopeDef { seed });
        }
        if let Some((voices, voices_at)) = poly {
            let definition = poly_name(name, slot_name);
            let generated = generate(&definition, voices, module, interface, &matched, &content);
            for problem in generated.problems {
                out.errors
                    .push((file, voices_at, format!("{slot_text}: {problem}")));
            }
            if let Some(instance) = out.def.instances.iter_mut().find(|i| i.name == *slot_name) {
                instance.module = definition;
            }
            if let Some(v) = resolution.voices.as_mut() {
                v.voices = (0..voices.count).map(|e| format!("v{e}")).collect();
            }
            out.generated.push(generated.def);
            renames.insert(slot_name, (true, generated.host));
        } else {
            renames.insert(slot_name, (true, matched));
        }
        out.resolutions.push(resolution);
    }

    // ADR 0045 §4: the ends of an auto port that no renamed wire carries
    // (an empty slot, an unmatched port) agree with its defining end in
    // shape; the graph judges the others.
    for (slot_name, interface) in &interfaces {
        let slot_text = level.slot_text(slot_name);
        for port in &interface.ports {
            let Some(auto) = &port.auto else {
                continue;
            };
            let carried = renames
                .get(slot_name)
                .is_some_and(|(loaded, matched)| *loaded && matched.contains_key(&port.name));
            if carried || port.pinned(Field::Shape) || auto.from.end != AutoEnd::Host {
                continue;
            }
            let Some(defining) = inferred.defining(slot_name, &port.name) else {
                continue;
            };
            let input = port.role == Role::Input;
            for (index, connection) in spans.connections.iter().enumerate() {
                let (here, there) = if input {
                    (&connection.to, &connection.from)
                } else {
                    (&connection.from, &connection.to)
                };
                if split(&here.0) != Some((slot_name, port.name.as_str())) || there.0 == defining {
                    continue;
                }
                let Some(other) = level.known(ports, &inferred.resolved, &there.0, input) else {
                    continue;
                };
                if other.shape != port.shape {
                    let error = (
                        file,
                        here.1.start,
                        format!(
                            "`{slot_text}.{}` (auto) is {}, from `{}`; `{}` {} {}",
                            port.name,
                            shape_text(port.shape),
                            level.qualified(defining),
                            level.qualified(&there.0),
                            if input { "sends" } else { "takes" },
                            shape_text(other.shape)
                        ),
                    );
                    if input {
                        input_reported.insert(index);
                        out.errors.push(error);
                    } else {
                        output_side.push((index, error));
                    }
                }
            }
        }
    }

    for (index, error) in output_side {
        if !input_reported.contains(&index) {
            out.errors.push(error);
        }
    }

    // The wires: renamed through the matches, or left out.
    let mut connections = Vec::new();
    let mut connection_spans = Vec::new();
    for (connection, connection_span) in def.connections.iter().zip(&spans.connections) {
        let rename = |endpoint: &str| -> Option<Option<String>> {
            let (instance, port) = split(endpoint)?;
            let (loaded, matched) = renames.get(instance)?;
            if !loaded {
                return Some(None);
            }
            Some(
                matched
                    .get(port)
                    .map(|target| format!("{instance}.{target}")),
            )
        };
        // A wire on an export a child lost to its own slot goes too.
        let lost = |endpoint: &str| {
            split(endpoint).is_some_and(|(instance, port)| {
                modules
                    .get(instance)
                    .and_then(|m| vanished.get(*m))
                    .is_some_and(|names| names.contains(port))
            })
        };
        if lost(&connection.from) || lost(&connection.to) {
            continue;
        }
        let from = rename(&connection.from);
        let to = rename(&connection.to);
        if matches!(from, Some(None)) || matches!(to, Some(None)) {
            let text = format!("{} -> {}", connection.from, connection.to);
            for side in [&connection.from, &connection.to] {
                if let Some((instance, _)) = split(side)
                    && let Some(resolution) = out
                        .resolutions
                        .iter_mut()
                        .find(|r| r.slot.rsplit('/').next() == Some(instance))
                    && !resolution.dropped.contains(&text)
                {
                    resolution.dropped.push(text.clone());
                }
            }
            continue;
        }
        let mut connection = connection.clone();
        let mut connection_span = connection_span.clone();
        // ADR 0045 §4: what the graph's errors on the renamed wire name.
        for (source, endpoint, other) in [
            (true, &connection.from, &connection.to),
            (false, &connection.to, &connection.from),
        ] {
            if let Some(end) = slot_end(&level, &interfaces, &renames, source, endpoint, other) {
                connection_span.slot_ends.push(end);
            }
        }
        if let Some(Some(from)) = from {
            connection.from = from.clone();
            connection_span.from.0 = from;
        }
        if let Some(Some(to)) = to {
            connection.to = to.clone();
            connection_span.to.0 = to;
        }
        connections.push(connection);
        connection_spans.push(connection_span);
    }
    out.def.connections = connections;
    out.spans.connections = connection_spans;
    exports(&mut out, &renames, &interfaces, &fed, name);
    out
}

/// ADR 0045 §4: the slot end `endpoint` of a host wire (its `from` when
/// `source`; `other` its other end, as written), renamed to the content's
/// port: what a graph error on the wire names.
fn slot_end(
    level: &Level<'_>,
    interfaces: &BTreeMap<&str, &Interface>,
    renames: &BTreeMap<&str, (bool, BTreeMap<String, String>)>,
    source: bool,
    endpoint: &str,
    other: &str,
) -> Option<SlotEnd> {
    let (instance, port) = split(endpoint)?;
    let (true, matched) = renames.get(instance)? else {
        return None;
    };
    let target = matched.get(port)?;
    let declared = interfaces.get(instance)?.port(port)?;
    let load = level
        .spans
        .contents
        .get(instance)
        .and_then(|c| c.slot.as_ref())
        .and_then(|s| s.load.as_ref())
        .map_or(
            level.modules.get(instance).copied().unwrap_or(""),
            |(l, _)| l.as_str(),
        );
    let how = declared
        .auto
        .as_ref()
        .map(|auto| match (&auto.from.end, &auto.from.port) {
            (AutoEnd::Host, Some(port)) => format!("auto, from {port}"),
            (AutoEnd::Content, Some(port)) => format!("auto, from the content's {port}"),
            _ => "auto".to_owned(),
        });
    Some(SlotEnd {
        source,
        port: format!("{}.{port}", level.slot_text(instance)),
        how,
        reaches: if source {
            level.qualified(other)
        } else {
            format!("{load}'s {target}")
        },
    })
}
