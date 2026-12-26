//! Included projects merged into the project that includes them.

use std::collections::{BTreeMap, BTreeSet};

use signal_core::{Direction, PortShape, Registry, fnv1a64};
use signal_graph::{CompositeDef, InputExport, OutputExport};

use super::{INCLUDED, IncludeInfo, is_root, key, reroot, rewrite_includes, root_name, shown_path};
use crate::diagnostic::{Diagnostic, Severity};
use crate::locate::DefSpans;
use crate::{PROJECT_FILE, Project, SourceFile};

impl Project {
    /// Renames this project's own definitions `<id>/<name>` (its root
    /// `<id>/project.toml`) and its patterns `<id>/<name>`, with every
    /// reference to them: it is now content of another project.
    pub(crate) fn qualify(&mut self, id: &str) {
        let own: BTreeSet<String> = self.composites.iter().map(|c| c.name.clone()).collect();
        let patterns: BTreeSet<String> = self
            .patterns
            .keys()
            .filter(|name| !name.contains('/'))
            .cloned()
            .collect();
        let qualified = |name: &str| format!("{id}/{name}");
        let rename = |module: &mut String| {
            if own.contains(module.as_str()) {
                *module = qualified(module);
            }
        };
        self.root.name = root_name(id);
        for instance in &mut self.root.instances {
            rename(&mut instance.module);
        }
        for composite in &mut self.composites {
            composite.name = qualified(&composite.name);
            for instance in &mut composite.instances {
                rename(&mut instance.module);
            }
        }
        let respan = |spans: &mut DefSpans| {
            for instance in spans.instances.values_mut() {
                rename(&mut instance.module);
                if let Some((pattern, _)) = &mut instance.pattern
                    && patterns.contains(pattern.as_str())
                {
                    *pattern = qualified(pattern);
                }
            }
        };
        respan(&mut self.spans.root);
        let composites = std::mem::take(&mut self.spans.composites);
        for (name, mut spans) in composites {
            if own.contains(&name) {
                respan(&mut spans);
                self.spans.composites.insert(qualified(&name), spans);
            } else {
                self.spans.composites.insert(name, spans);
            }
        }
        let stored = std::mem::take(&mut self.patterns);
        for (name, pattern) in stored {
            let name = if patterns.contains(&name) {
                qualified(&name)
            } else {
                name
            };
            self.patterns.insert(name, pattern);
        }
        self.content.id = Some(id.to_owned());
        self.content.ids.push(id.to_owned());
    }

    /// Merges what every directly included project brings into this one:
    /// its definitions, files, spans, patterns and library composites, then
    /// makes the `set` copies.
    pub(crate) fn merge_included(&mut self) {
        let projects = std::mem::take(&mut self.content.projects);
        for included in projects.values() {
            let project = &included.project;
            let base = self.content.files.len();
            let (own, library) = (project.files.len(), project.library.len());
            let remap = |file: usize| {
                INCLUDED
                    + base
                    + if file >= INCLUDED {
                        own + library + (file - INCLUDED)
                    } else {
                        file
                    }
            };
            let shown = &included.shown;
            let files = project
                .files
                .iter()
                .chain(project.library.iter().map(|l| &l.source))
                .chain(&project.content.files);
            for file in files {
                self.content.files.push(SourceFile {
                    path: shown_path(shown, &file.path),
                    text: file.text.clone(),
                });
            }
            let mut root = project.spans.root.clone();
            root.file = remap(root.file);
            self.spans
                .composites
                .entry(project.root.name.clone())
                .or_insert(root);
            for (name, spans) in &project.spans.composites {
                let mut spans = spans.clone();
                spans.file = remap(spans.file);
                self.spans.composites.entry(name.clone()).or_insert(spans);
            }
            let defs = std::iter::once(&project.root)
                .chain(&project.composites)
                .chain(&project.content.defs);
            for def in defs {
                if !self.content.defs.iter().any(|d| d.name == def.name) {
                    self.content.defs.push(def.clone());
                }
            }
            for composite in &project.library {
                if !self.library.iter().any(|l| l.name == composite.name) {
                    self.library.push(composite.clone());
                }
            }
            for (name, (file, pattern)) in &project.patterns {
                self.patterns
                    .entry(name.clone())
                    .or_insert_with(|| (remap(*file), pattern.clone()));
            }
            for id in &project.content.ids {
                if !self.content.ids.contains(id) {
                    self.content.ids.push(id.clone());
                }
            }
            let warnings = project.content.warnings.clone();
            self.content.warnings.extend(reroot(shown, warnings));
        }
        self.content.projects = projects;

        // The `set` copies: the root with the overrides on its instances.
        let entries = self.content.entries.clone();
        for entry in entries {
            let Some(variant) = &entry.variant else {
                continue;
            };
            let id = entry.canonical.display().to_string();
            let root = root_name(&id);
            let Some(mut def) = self.content.defs.iter().find(|d| d.name == root).cloned() else {
                continue;
            };
            def.name = variant.clone();
            for (key, value) in &entry.set {
                let Some((inner, parameter)) = key.split_once('.') else {
                    continue;
                };
                if let Some(instance) = def.instances.iter_mut().find(|i| i.name == inner) {
                    instance.parameters.insert(parameter.to_owned(), *value);
                }
            }
            if let Some(spans) = self.spans.composites.get(&root).cloned() {
                self.spans.composites.insert(variant.clone(), spans);
            }
            self.content.defs.push(def);
        }
    }

    /// The projects this one includes or loads into slots, directly, in
    /// definition then instance order (ADR 0035 §8: each with the rate it
    /// is written for, to note when it plays at another).
    pub fn includes(&self) -> Vec<IncludeInfo> {
        self.content
            .entries
            .iter()
            .filter_map(|entry| {
                let project = &self.content.projects.get(&entry.canonical)?.project;
                Some(IncludeInfo {
                    key: key(&entry.def, &entry.instance),
                    path: entry.written.clone(),
                    slot: entry.slot,
                    name: project.name.clone(),
                    seed: entry.seed,
                    sample_rate: project.sample_rate,
                })
            })
            .collect()
    }

    /// ADR 0035 §10: the patterns of the project the top-level instance `key`
    /// includes, by their names in it (`melody`), with their kinds; empty
    /// for no such include.
    pub fn include_patterns(&self, key: &str) -> Vec<(String, &'static str)> {
        let Some(entry) = self
            .content
            .entries
            .iter()
            .find(|e| e.def.is_empty() && e.instance == key)
        else {
            return Vec::new();
        };
        let Some(included) = self.content.projects.get(&entry.canonical) else {
            return Vec::new();
        };
        let prefix = format!("{}/", entry.canonical.display());
        included
            .project
            .patterns()
            .filter_map(|(name, kind)| Some((name.strip_prefix(&prefix)?.to_owned(), kind)))
            .collect()
    }

    /// ADR 0035 §8: a note for every include written for another rate than
    /// `rate`, the rate the host plays at, and for every sample
    /// ([`sample_notes`](Project::sample_notes)). Never an error.
    pub fn rate_notes(&self, rate: u32) -> Vec<String> {
        self.includes()
            .iter()
            .filter_map(|include| include.rate_note(rate))
            .chain(self.sample_notes(rate))
            .collect()
    }

    /// ADR 0035 §13: the files of every include, by
    /// `include:<key>/<path>` (an include's own includes nested the same
    /// way), with their FNV-1a 64: what the manifest's
    /// `project_file_hashes` adds. Empty without includes.
    pub fn include_file_hashes(&self) -> BTreeMap<String, String> {
        let mut hashes = BTreeMap::new();
        for entry in &self.content.entries {
            let Some(included) = self.content.projects.get(&entry.canonical) else {
                continue;
            };
            let prefix = format!("include:{}/", key(&entry.def, &entry.instance));
            for (path, hash) in included.project.file_hashes() {
                hashes.insert(format!("{prefix}{path}"), hash);
            }
        }
        hashes
    }

    /// Every project file's hash, its samples' (ADR 0056 §1) and every
    /// include's ([`include_file_hashes`](Project::include_file_hashes)).
    fn file_hashes(&self) -> BTreeMap<String, String> {
        let mut hashes: BTreeMap<String, String> = self
            .files
            .iter()
            .map(|f| {
                (
                    f.path.clone(),
                    format!("{:016x}", fnv1a64(f.text.as_bytes())),
                )
            })
            .collect();
        hashes.extend(self.sample_file_hashes());
        hashes.extend(self.include_file_hashes());
        hashes
    }

    /// ADR 0035 §13: the files of a self-contained copy of the project, as
    /// a session's plan version holds them (`session-format.md` §3): its
    /// own files, with each include's `project` (or a slot's `load`) value
    /// rewritten to `includes/<key>` (only those values, with `toml_edit`),
    /// and each included project's copy under `includes/<key>/`, nested the
    /// same way. Without includes, the project's files as they are. A copy
    /// of a copy is the same files, so a loaded copy checks itself.
    pub fn session_copy(&self) -> Vec<SourceFile> {
        let mut folders: BTreeMap<String, String> = BTreeMap::new();
        for entry in &self.content.entries {
            let key = key(&entry.def, &entry.instance);
            folders.insert(key.clone(), format!("includes/{key}"));
        }
        let mut files = Vec::new();
        for file in &self.files {
            let def = if file.path == PROJECT_FILE {
                Some(String::new())
            } else {
                file.path
                    .strip_prefix("composites/")
                    .and_then(|n| n.strip_suffix(".toml"))
                    .map(str::to_owned)
            };
            let text = def
                .filter(|_| !folders.is_empty())
                .and_then(|def| rewrite_includes(&file.text, &def, &folders))
                .unwrap_or_else(|| file.text.clone());
            files.push(SourceFile {
                path: file.path.clone(),
                text,
            });
        }
        for entry in &self.content.entries {
            let Some(included) = self.content.projects.get(&entry.canonical) else {
                continue;
            };
            let at = &folders[&key(&entry.def, &entry.instance)];
            for file in included.project.session_copy() {
                files.push(SourceFile {
                    path: format!("{at}/{}", file.path),
                    text: file.text,
                });
            }
        }
        files
    }

    /// ADR 0056 §1: [`Project::sample_files`] with each included project's
    /// under its `includes/<key>/` folder, nested as
    /// [`session_copy`](Project::session_copy) nests their text: a session
    /// version holds every WAV it plays.
    pub fn session_samples(&self) -> Vec<(String, std::sync::Arc<[u8]>)> {
        let mut files = self.sample_files();
        for entry in &self.content.entries {
            let Some(included) = self.content.projects.get(&entry.canonical) else {
                continue;
            };
            let at = format!("includes/{}", key(&entry.def, &entry.instance));
            for (path, bytes) in included.project.session_samples() {
                files.push((format!("{at}/{path}"), bytes));
            }
        }
        files
    }

    /// ADR 0035 §13: the manifest's `included_projects`, one per include
    /// entry; empty without includes.
    pub fn included_projects(&self) -> Vec<signal_engine::IncludedProject> {
        self.content
            .entries
            .iter()
            .filter_map(|entry| {
                let project = &self.content.projects.get(&entry.canonical)?.project;
                let lines: String = project
                    .file_hashes()
                    .iter()
                    .map(|(path, hash)| format!("{path} {hash}\n"))
                    .collect();
                Some(signal_engine::IncludedProject {
                    key: key(&entry.def, &entry.instance),
                    path: entry.written.clone(),
                    name: project.name.clone(),
                    seed: entry.seed,
                    files_fnv1a64: format!("{:016x}", fnv1a64(lines.as_bytes())),
                })
            })
            .collect()
    }

    /// ADR 0035 §1: every `set` key names a parameter of the included
    /// project's top-level instance (a primitive's declared parameter, a
    /// composite's exported one); an error at the key otherwise.
    pub(crate) fn check_set(
        &self,
        defs: &[CompositeDef],
        registry: &Registry,
        errors: &mut Vec<Diagnostic>,
    ) {
        for entry in &self.content.entries {
            let Some(included) = self.content.projects.get(&entry.canonical) else {
                continue;
            };
            for ((key, _), &(file, offset)) in entry.set.iter().zip(&entry.set_at) {
                let Some((inner, parameter)) = key.split_once('.') else {
                    continue;
                };
                let Some(instance) = included
                    .project
                    .root
                    .instances
                    .iter()
                    .find(|i| i.name == inner)
                else {
                    continue;
                };
                let known = match signal_graph::ports_of(&instance.module, defs, registry) {
                    Ok(ports) => ports.iter().any(|p| p.parameter && p.name == parameter),
                    // A broken module is reported where it is written.
                    Err(_) => true,
                };
                if !known {
                    let message = format!(
                        "{}: `set` key `{key}`: `{inner}` of {} has no parameter `{parameter}`",
                        entry.instance, included.project.name
                    );
                    let diagnostic = self.diagnostic(
                        Severity::Error,
                        crate::locate::Location { file, offset },
                        message,
                    );
                    if !errors.contains(&diagnostic) {
                        errors.push(diagnostic);
                    }
                }
            }
        }
    }

    /// The included definitions as the plan uses them (ADR 0035 §2–3):
    /// every sink planned as its tap, and a root without `[exports]
    /// outputs` exporting its sinks' channels from the taps. A sink type
    /// without a tap is an error at the instance, in its file.
    pub(crate) fn tapped(
        &self,
        registry: &Registry,
        errors: &mut Vec<Diagnostic>,
    ) -> Vec<CompositeDef> {
        let mut defs = self.content.defs.clone();
        // ADR 0038 §7: a discrete device slot's composite exports what its
        // tap gives, `<port>_out`, as a sink's tap does.
        let mut discrete: BTreeMap<String, Vec<String>> = BTreeMap::new();
        // ADR 0038 §7: a discrete capture side's composite takes what its
        // pass-through passes, an input `<port>_in` for each output.
        let mut captures: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for def in &mut defs {
            if !crate::device::is_discrete_composite(&def.name) {
                continue;
            }
            if def.exports.inputs.is_empty() {
                def.exports.inputs = def
                    .exports
                    .outputs
                    .iter()
                    .map(|e| InputExport {
                        name: format!("{}_in", e.name),
                        to: vec![format!("{}_in", e.from)],
                    })
                    .collect();
                let ports = def.exports.outputs.iter().map(|e| e.name.clone()).collect();
                captures.insert(def.name.clone(), ports);
                continue;
            }
            let ports: Vec<String> = def.exports.inputs.iter().map(|e| e.name.clone()).collect();
            def.exports.outputs = def
                .exports
                .inputs
                .iter()
                .filter_map(|e| {
                    Some(OutputExport {
                        name: format!("{}_out", e.name),
                        from: format!("{}_out", e.to.first()?),
                    })
                })
                .collect();
            discrete.insert(def.name.clone(), ports);
        }
        for def in &mut defs {
            let root = is_root(&def.name);
            let mut defaults = Vec::new();
            // ADR 0038 §7: the root's capture sides as inputs the host wires,
            // `<slot>_<port>`.
            let mut capture_inputs: Vec<(InputExport, crate::locate::Location)> = Vec::new();
            for instance in &mut def.instances {
                let location = self
                    .spans
                    .composites
                    .get(&def.name)
                    .and_then(|spans| {
                        let at = spans.instances.get(&instance.name)?.module_span.start;
                        Some(crate::locate::Location {
                            file: spans.file,
                            offset: at,
                        })
                    })
                    .unwrap_or(crate::locate::Location { file: 0, offset: 0 });
                if root && let Some(ports) = discrete.get(&instance.module) {
                    for port in ports {
                        defaults.push(OutputExport {
                            name: port.clone(),
                            from: format!("{}.{port}_out", instance.name),
                        });
                    }
                    continue;
                }
                if root && let Some(ports) = captures.get(&instance.module) {
                    for port in ports {
                        let export = InputExport {
                            name: format!("{}_{port}", instance.name),
                            to: vec![format!("{}.{port}_in", instance.name)],
                        };
                        capture_inputs.push((export, location));
                    }
                    continue;
                }
                let Some(module_type) = registry.get(&instance.module) else {
                    continue;
                };
                let descriptor = module_type.descriptor;
                let at = location;
                let location = || at;
                // ADR 0038 §7: only the host's roles reach the machine. An
                // included capture side is its pass-through, its outputs
                // the inputs the host wires or leaves at 0; a source with
                // none is refused rather than opening the machine's input
                // (the audit of 2026-11-15).
                if let Some(pass) = descriptor
                    .source
                    .and_then(|_| crate::device::pass_of_source(descriptor.type_name))
                {
                    if root {
                        let outputs = descriptor.ports.iter().filter(|p| {
                            p.direction == Direction::Out && p.shape == PortShape::Signal
                        });
                        for port in outputs {
                            let export = InputExport {
                                name: format!("{}_{}", instance.name, port.name),
                                to: vec![format!("{}.{}_in", instance.name, port.name)],
                            };
                            capture_inputs.push((export, at));
                        }
                    }
                    instance.module = pass;
                    continue;
                }
                if descriptor.source.is_some() {
                    let message = format!(
                        "{}: `{}` captures from the machine and has no pass-through, so this project cannot play inside another; only the host captures (ADR 0038 §7)",
                        instance.name, descriptor.type_name
                    );
                    let diagnostic = self.diagnostic(Severity::Error, location(), message);
                    if !errors.contains(&diagnostic) {
                        errors.push(diagnostic);
                    }
                    continue;
                }
                if descriptor.sink.is_none() {
                    continue;
                }
                let Some(tap) = registry.sink_tap(descriptor.type_name) else {
                    let location = location();
                    let message = format!(
                        "{}: `{}` is a sink with no tap, so this project cannot play inside another (ADR 0035 §3)",
                        instance.name, descriptor.type_name
                    );
                    let diagnostic = self.diagnostic(Severity::Error, location, message);
                    if !errors.contains(&diagnostic) {
                        errors.push(diagnostic);
                    }
                    continue;
                };
                instance.module = tap.to_owned();
                if root {
                    let channels = descriptor
                        .ports
                        .iter()
                        .filter(|p| p.direction == Direction::In && p.shape == PortShape::Signal);
                    for port in channels {
                        defaults.push(OutputExport {
                            name: port.name.to_owned(),
                            from: format!("{}.{}_out", instance.name, port.name),
                        });
                    }
                }
            }
            // ADR 0035 §2: no `[exports] outputs`: the sinks' channels.
            if root && def.exports.outputs.is_empty() {
                def.exports.outputs = defaults;
            }
            for (export, location) in capture_inputs {
                let taken = def.exports.inputs.iter().any(|e| e.name == export.name)
                    || def.exports.outputs.iter().any(|e| e.name == export.name)
                    || def.exports.parameters.iter().any(|e| e.name == export.name);
                if taken {
                    let message = format!(
                        "`{}` is exported already, and the capture side it names becomes that input inside another project (ADR 0038 §7); rename the export",
                        export.name
                    );
                    let diagnostic = self.diagnostic(Severity::Error, location, message);
                    if !errors.contains(&diagnostic) {
                        errors.push(diagnostic);
                    }
                    continue;
                }
                def.exports.inputs.push(export);
            }
        }
        defs
    }
}
