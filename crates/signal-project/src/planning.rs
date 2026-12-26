//! The graph a project plans as.

use std::collections::BTreeMap;

use signal_core::Registry;
use signal_graph::{CompositeDef, GraphWarning, InstanceDef, build_plan};

use super::builder::push_unique;

use super::loading::{constants_beyond_range, kept_until};
use super::locate::{Location, Locator, Root};

use super::{Diagnostic, PLAN_VERSION, Planned, Project, Severity, device, include, locate};

impl Project {
    /// Builds the execution plan with the module types of `registry`.
    ///
    /// Every composite file is validated: those the project reaches through
    /// its instances as part of the project, every other one as if it were
    /// instantiated once under its own name (its warnings are dropped). Errors
    /// of the first failing graph stage are reported, as `build_plan` does.
    ///
    /// Every included project (ADR 0035) is first planned alone, by every
    /// rule; its problems are located in its files. Inside the host its
    /// sinks are their taps, and slots (ADR 0037) are resolved into
    /// ordinary instances of their content before the graph sees them.
    pub fn plan(&self, registry: &Registry) -> Result<Planned, Vec<Diagnostic>> {
        let mut errors = Vec::new();
        for (canonical, included) in &self.content.projects {
            let Err(found) = included.project.plan(registry) else {
                continue;
            };
            let count = found.len();
            for diagnostic in include::reroot(&included.shown, found) {
                push_unique(&mut errors, diagnostic);
            }
            for entry in self
                .content
                .entries
                .iter()
                .filter(|e| e.canonical == *canonical)
            {
                let location = self.entry_location(&entry.def, &entry.instance);
                let message = format!(
                    "{}: `{}` does not plan ({count} problem{} in its files)",
                    entry.instance,
                    entry.written,
                    if count == 1 { "" } else { "s" }
                );
                push_unique(
                    &mut errors,
                    self.diagnostic(Severity::Error, location, message),
                );
            }
        }
        if !errors.is_empty() {
            return Err(errors);
        }

        // The project's composites and the library composites it references
        // (ADR 0027 §4), resolved alike by their module references, then
        // what its includes bring, their sinks as taps (ADR 0035 §3).
        let mut definitions = self.definitions();
        definitions.extend(self.tapped(registry, &mut errors));
        self.check_set(&definitions, registry, &mut errors);
        self.check_snapshot_exclude(&definitions, registry, &mut errors);
        if !errors.is_empty() {
            return Err(errors);
        }
        let mut root_def = self.root.clone();
        // ADR 0035 §2: alone, an export of a sink's tap output
        // (`out.l_out`) names what the sink becomes when the project is
        // included; it is checked against the tap, and left out here.
        root_def.exports.outputs.retain(|export| {
            let Some((instance, port)) = export.from.split_once('.') else {
                return true;
            };
            let tap = self
                .root
                .instances
                .iter()
                .find(|i| i.name == instance)
                .and_then(|i| registry.get(&i.module))
                .filter(|t| t.descriptor.sink.is_some())
                .and_then(|t| registry.sink_tap(t.descriptor.type_name))
                .and_then(|tap| registry.get(tap));
            match tap {
                Some(tap) => !tap
                    .descriptor
                    .ports
                    .iter()
                    .any(|p| p.name == port && p.direction == signal_core::Direction::Out),
                None => true,
            }
        });
        let mut spans = self.spans.clone();
        let mut extra_warnings = self.content.warnings.clone();
        let slots = self.resolve_slots(
            &mut root_def,
            &mut definitions,
            &mut spans,
            registry,
            &mut errors,
            &mut extra_warnings,
        );
        if !errors.is_empty() {
            return Err(errors);
        }
        let root = Locator {
            map: &spans,
            root: Root::Project,
        };
        let planned = match build_plan(&root_def, &definitions, registry, PLAN_VERSION) {
            Ok(plan) => {
                let mut warnings = Vec::new();
                let mut corrected = Vec::new();
                for warning in extra_warnings {
                    push_unique(&mut warnings, warning);
                }
                let constants = constants_beyond_range(&plan);
                for warning in plan.warnings.iter().chain(&constants) {
                    let location = root.warning(warning);
                    let mut diagnostic =
                        self.diagnostic(Severity::Warning, location, warning.to_string());
                    if let GraphWarning::ParameterCorrected { value, .. } = warning {
                        diagnostic
                            .message
                            .push_str(&kept_until(&diagnostic.file, *value));
                        push_unique(&mut corrected, diagnostic.clone());
                    }
                    push_unique(&mut warnings, diagnostic);
                }
                let generated = definitions
                    .iter()
                    .filter(|d| d.name.starts_with("poly:"))
                    .cloned()
                    .collect();
                Some(Planned {
                    plan,
                    warnings,
                    corrected,
                    slots,
                    generated,
                })
            }
            Err(graph_errors) => {
                for error in &graph_errors {
                    let location = root.error(error);
                    let message = root
                        .slot_message(error)
                        .unwrap_or_else(|| error.to_string());
                    push_unique(
                        &mut errors,
                        self.diagnostic(Severity::Error, location, message),
                    );
                }
                None
            }
        };

        let reachable = self.reachable_composites();
        for composite in &definitions {
            // An include's own composites were validated when it was
            // planned alone.
            if reachable.contains(composite.name.as_str()) || composite.name.contains('/') {
                continue;
            }
            // A library composite's instance is named by its name without
            // `lib.` (an instance name has no dot).
            let synthetic = CompositeDef {
                name: String::new(),
                instances: vec![InstanceDef {
                    name: locate::instance_name(&composite.name).to_owned(),
                    module: composite.name.clone(),
                    parameters: BTreeMap::new(),
                    scope: None,
                }],
                ..CompositeDef::default()
            };
            if let Err(graph_errors) = build_plan(&synthetic, &definitions, registry, PLAN_VERSION)
            {
                let locator = Locator {
                    map: &spans,
                    root: Root::Composite(&composite.name),
                };
                for error in &graph_errors {
                    let location = locator.error(error);
                    let message = locator
                        .slot_message(error)
                        .unwrap_or_else(|| error.to_string());
                    push_unique(
                        &mut errors,
                        self.diagnostic(Severity::Error, location, message),
                    );
                }
            }
        }

        // ADR 0038 §5.4: a role may have several versions, one per layout;
        // two of one layout are an error.
        if let Some(planned) = &planned {
            let sides = device::play_sides(self, &planned.plan);
            for (address, role, layout) in device::repeated_layouts(&sides) {
                let message = format!(
                    "{address}: another output already plays role `{role}` in `{layout}`; a role's versions differ in layout, or give it its own role (`device = {{ play = \"{layout}\", role = \"…\" }}`)"
                );
                push_unique(&mut errors, self.instance_error(&address, message));
            }
        }
        self.check_categories(registry, &mut errors);
        let tables = self.tables(registry, &mut errors);
        match planned {
            Some(mut planned) if errors.is_empty() => {
                for instance in &mut planned.plan.instances {
                    instance.table = root
                        .pattern(&instance.address)
                        .and_then(|name| tables.get(&(name, instance.type_name)))
                        .cloned();
                }
                Ok(planned)
            }
            _ => Err(errors),
        }
    }

    /// Where the instance `instance` of the definition `def` (`""`: the
    /// root) is written: its module, project or load value.
    fn entry_location(&self, def: &str, instance: &str) -> Location {
        let spans = if def.is_empty() {
            Some(&self.spans.root)
        } else {
            self.spans.composites.get(def)
        };
        spans
            .and_then(|spans| {
                let at = spans.instances.get(instance)?.module_span.start;
                Some(Location {
                    file: spans.file,
                    offset: at,
                })
            })
            .unwrap_or(Location { file: 0, offset: 0 })
    }

    /// The project's composites, then the library composites it references.
    pub(super) fn definitions(&self) -> Vec<CompositeDef> {
        let library = self.library.iter().map(|l| &l.def);
        self.composites.iter().chain(library).cloned().collect()
    }
}
