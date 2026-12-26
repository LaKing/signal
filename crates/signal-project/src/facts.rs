//! What a loaded project says of itself: its tables, samples, pins and names.

use std::collections::{BTreeMap, BTreeSet};

use signal_core::{InstanceAddress, Registry, Table};
use signal_graph::{CompositeDef, ExecutionPlan};

use super::builder::push_unique;

use super::locate::{Location, Locator, Root};

use super::{Diagnostic, PROJECT_FILE, Project, Severity, device, include, locate, pattern, slot};

impl Project {
    /// ADR 0038 §3: the project's device slots, by top-level instance name,
    /// with their role and layout. A `std.audio_out` written as a module is
    /// none of them (it is the `main` stereo play side).
    pub fn device_slots(&self) -> &BTreeMap<String, device::DeviceSlot> {
        &self.spans.root.devices
    }

    /// The library composites the plan instantiates, transitively, with
    /// their content hashes (ADR 0027 §4, ADR 0008): the render manifest's
    /// `library_composite_hashes`. A library composite only an unused
    /// project composite references is not listed.
    pub fn library_hashes(&self) -> BTreeMap<String, String> {
        let reached = self.reachable_composites();
        self.library
            .iter()
            .filter(|l| reached.contains(l.name.as_str()))
            .map(|l| (l.name.clone(), l.hash.clone()))
            .collect()
    }

    /// The `category` a composite (of the project or the library) declares.
    pub fn category(&self, composite: &str) -> Option<&str> {
        let spans = self.spans.composites.get(composite)?;
        spans.category.as_ref().map(|(c, _)| c.as_str())
    }

    /// The `description` a composite (of the project or the library) gives.
    pub fn description(&self, composite: &str) -> Option<&str> {
        self.spans.composites.get(composite)?.description.as_deref()
    }

    /// ADR 0027 §1: a composite's `category` is one of the palette groups,
    /// those the registry's types carry (the vocabulary is the library's
    /// that registers them, never this crate's).
    pub(super) fn check_categories(&self, registry: &Registry, errors: &mut Vec<Diagnostic>) {
        let known: BTreeSet<&str> = registry
            .iter()
            .filter_map(|t| t.descriptor.category)
            .collect();
        for def in self.spans.composites.values() {
            let Some((category, span)) = &def.category else {
                continue;
            };
            if !known.contains(category.as_str()) {
                let list: Vec<&str> = known.iter().copied().collect();
                let location = Location {
                    file: def.file,
                    offset: span.start,
                };
                let message = format!(
                    "unknown category `{category}`; categories: {}",
                    list.join(", ")
                );
                push_unique(errors, self.diagnostic(Severity::Error, location, message));
            }
        }
    }

    /// ADR 0028 §3, §4: every instance that names a pattern, in the project
    /// and in every composite (used or not), takes one of the kind its type
    /// declares; each such pattern is compiled by the type's library. Returns
    /// the tables by (pattern, type); refusals go to `errors`, at the
    /// instance's `pattern` value.
    pub(super) fn tables<'s>(
        &'s self,
        registry: &Registry,
        errors: &mut Vec<Diagnostic>,
    ) -> BTreeMap<(&'s str, &'static str), Table> {
        let mut tables = BTreeMap::new();
        let defs = std::iter::once(&self.spans.root).chain(self.spans.composites.values());
        for def in defs {
            for (name, instance) in &def.instances {
                let Some((pattern, span)) = &instance.pattern else {
                    continue;
                };
                // Unknown modules and composites are reported elsewhere.
                let (Some(module_type), Some((_, source))) =
                    (registry.get(&instance.module), self.patterns.get(pattern))
                else {
                    continue;
                };
                let type_name = module_type.descriptor.type_name;
                let file = format!("{}/{pattern}.toml", pattern::PATTERNS);
                let location = Location {
                    file: def.file,
                    offset: span.start,
                };
                let refused = match registry.table_rule(type_name) {
                    None => Some(format!(
                        "{name}: `{type_name}` takes no pattern, so it cannot take {file}"
                    )),
                    Some(rule) if rule.kind != source.kind => Some(format!(
                        "{name}: `{type_name}` takes a `{}` pattern; {file} is `{}`",
                        rule.kind, source.kind
                    )),
                    Some(_) if tables.contains_key(&(pattern.as_str(), type_name)) => None,
                    Some(rule) => match (rule.compile)(&source.header, &source.rows) {
                        Ok(table) => {
                            tables.insert((pattern.as_str(), type_name), table);
                            None
                        }
                        Err(why) => Some(format!("{name}: {file}: {why}")),
                    },
                };
                if let Some(message) = refused {
                    push_unique(errors, self.diagnostic(Severity::Error, location, message));
                }
            }
        }
        tables
    }

    /// ADR 0056 §1: each sample pattern's WAV file, by its path in the
    /// folder, with the FNV-1a 64 of its bytes: a render's
    /// `project_file_hashes` gain them (a sample is a project file).
    pub fn sample_file_hashes(&self) -> BTreeMap<String, String> {
        self.sample_files()
            .into_iter()
            .map(|(path, bytes)| (path, format!("{:016x}", signal_core::fnv1a64(&bytes))))
            .collect()
    }

    /// ADR 0056 §1: the project's own sample files as read (an include's
    /// stay its own), by path in the folder: a session copies them into
    /// each version.
    pub fn sample_files(&self) -> Vec<(String, std::sync::Arc<[u8]>)> {
        let mut files: Vec<(String, std::sync::Arc<[u8]>)> = Vec::new();
        for (name, (_, pattern)) in &self.patterns {
            // An included project's own patterns are qualified by its id
            // (`<id>/<name>`); deeper includes' carry more.
            let own = match &self.content.id {
                Some(id) => name
                    .strip_prefix(id.as_str())
                    .and_then(|n| n.strip_prefix('/')),
                None => Some(name.as_str()),
            };
            if own.is_none_or(|n| n.contains('/')) {
                continue;
            }
            if let (Some((path, _)), Some(bytes)) = (&pattern.file, &pattern.bytes)
                && !files.iter().any(|(p, _)| p == path)
            {
                files.push((path.clone(), bytes.clone()));
            }
        }
        files
    }

    /// ADR 0056 §1 (the review of 4d37bf8): each sample written at another
    /// rate than `rate`, the rate a run or render plays at, said: a sample
    /// is not resampled, so it plays faster or slower and pitched with it.
    /// Empty when every sample matches.
    pub fn sample_notes(&self, rate: u32) -> Vec<String> {
        let mut said: Vec<&str> = Vec::new();
        let mut notes = Vec::new();
        for (name, (_, pattern)) in &self.patterns {
            let (Some((file, _)), Some(&written)) = (&pattern.file, pattern.header.get(1)) else {
                continue;
            };
            if written == f64::from(rate) || said.contains(&file.as_str()) {
                continue;
            }
            said.push(file);
            notes.push(format!(
                "sample `{name}` ({file}) is written at {written} Hz and plays at {rate} Hz here: {:.3}× its speed and pitch (a sample is not resampled)",
                f64::from(rate) / written
            ));
        }
        notes
    }

    /// The `gpu` pins (M2.7-2) of `plan`'s instances (a plan of this
    /// project), by address: what a GPU host places them by.
    pub fn gpu_pins(&self, plan: &ExecutionPlan) -> BTreeMap<String, String> {
        let locator = Locator {
            map: &self.spans,
            root: Root::Project,
        };
        plan.instances
            .iter()
            .filter_map(|i| Some((i.address.to_string(), locator.pin(&i.address)?.to_owned())))
            .collect()
    }

    /// ADR 0041: the parameters of the top-level instance `instance` that
    /// its `snapshot_exclude` leaves out of snapshots (empty: all go in).
    pub fn snapshot_excluded(&self, instance: &str) -> BTreeSet<String> {
        self.spans
            .root
            .instances
            .get(instance)
            .map(|i| i.snapshot_exclude.iter().map(|(n, _)| n.clone()).collect())
            .unwrap_or_default()
    }

    /// ADR 0041: each name in a top-level instance's `snapshot_exclude` is
    /// one of its parameters (a composite's exported one), as a parameter
    /// key is.
    pub(super) fn check_snapshot_exclude(
        &self,
        defs: &[CompositeDef],
        registry: &Registry,
        errors: &mut Vec<Diagnostic>,
    ) {
        for (instance_name, spans) in &self.spans.root.instances {
            if spans.snapshot_exclude.is_empty() {
                continue;
            }
            // ADR 0037 §7: a slot's controls are its interface's parameters,
            // by their names, loaded or not (an interface that does not
            // resolve is reported where it is written).
            let slot = self
                .spans
                .root
                .contents
                .get(instance_name)
                .and_then(|c| c.slot.as_ref());
            let names: Vec<String> = match slot {
                Some(slot) => match &slot.interface {
                    Some(interface) => interface
                        .ports
                        .iter()
                        .filter(|p| p.role == slot::Role::Parameter)
                        .map(|p| p.name.clone())
                        .collect(),
                    None => continue,
                },
                None => {
                    let Some(instance) = self
                        .root
                        .instances
                        .iter()
                        .find(|i| i.name == *instance_name)
                    else {
                        continue;
                    };
                    // A module that does not resolve is reported where it is written.
                    let Ok(ports) = signal_graph::ports_of(&instance.module, defs, registry) else {
                        continue;
                    };
                    ports
                        .into_iter()
                        .filter(|p| p.parameter)
                        .map(|p| p.name)
                        .collect()
                }
            };
            let module = self
                .root
                .instances
                .iter()
                .find(|i| i.name == *instance_name)
                .map_or("", |i| i.module.as_str());
            for (name, span) in &spans.snapshot_exclude {
                if !names.contains(name) {
                    let location = locate::Location {
                        file: self.spans.root.file,
                        offset: span.start,
                    };
                    let diagnostic = self.diagnostic(
                        Severity::Error,
                        location,
                        format!(
                            "{instance_name}: `snapshot_exclude` names `{name}`, which is no parameter of {}",
                            // An include's content is planned under a qualified
                            // name (`<project id>/<name>`), no name to show.
                            if slot.is_some() {
                                "the slot's interface".to_owned()
                            } else if module.is_empty() || module.contains('/') {
                                "its content (the project it holds)".to_owned()
                            } else {
                                format!("`{module}`")
                            }
                        ),
                    );
                    push_unique(errors, diagnostic);
                }
            }
        }
    }

    /// An error located at the declaration of the instance at `address`, or at
    /// the start of `project.toml` if there is none.
    pub fn instance_error(&self, address: &InstanceAddress, message: String) -> Diagnostic {
        let locator = Locator {
            map: &self.spans,
            root: Root::Project,
        };
        self.diagnostic(Severity::Error, locator.declaration(address), message)
    }

    /// An error about the project's instances as a whole, located at the
    /// `[instances]` table (or the start of `project.toml`).
    pub fn instances_error(&self, message: String) -> Diagnostic {
        let offset = self
            .spans
            .root
            .instances_table
            .as_ref()
            .map_or(0, |s| s.start);
        self.diagnostic(Severity::Error, Location { file: 0, offset }, message)
    }

    /// The composites, of the project and the library, reachable from the
    /// project root through instance module references.
    pub(super) fn reachable_composites(&self) -> BTreeSet<&str> {
        let library = self.library.iter().map(|l| &l.def);
        let by_name: BTreeMap<&str, &CompositeDef> = self
            .composites
            .iter()
            .chain(library)
            .chain(&self.content.defs)
            .map(|c| (c.name.as_str(), c))
            .collect();
        let mut reached = BTreeSet::new();
        let mut pending: Vec<&str> = self
            .root
            .instances
            .iter()
            .map(|i| i.module.as_str())
            .collect();
        while let Some(module) = pending.pop() {
            if let Some(def) = by_name.get(module)
                && reached.insert(module)
            {
                pending.extend(def.instances.iter().map(|i| i.module.as_str()));
            }
        }
        reached
    }

    pub(super) fn diagnostic(
        &self,
        severity: Severity,
        location: Location,
        message: String,
    ) -> Diagnostic {
        // Library files are numbered after the project's, included
        // projects' files from `include::INCLUDED` on.
        let library = location
            .file
            .checked_sub(self.files.len())
            .and_then(|i| self.library.get(i))
            .map(|l| &l.source);
        let included = location
            .file
            .checked_sub(include::INCLUDED)
            .and_then(|i| self.content.files.get(i));
        // Qualified names read as written (`kick909`, not
        // `/…/studio/kick909`).
        let mut message = message;
        for id in &self.content.ids {
            message = message.replace(&format!("{id}/"), "");
        }
        let file = if location.file >= include::INCLUDED {
            included
        } else {
            self.files.get(location.file).or(library)
        };
        match file {
            Some(file) => {
                Diagnostic::at(severity, &file.path, &file.text, location.offset, message)
            }
            None => Diagnostic {
                severity,
                file: PROJECT_FILE.to_owned(),
                line: 1,
                column: 1,
                message,
            },
        }
    }
}
