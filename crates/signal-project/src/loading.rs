//! A project loaded from its sources, and checked as a whole.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use signal_core::{InstanceAddress, LIBRARY_PREFIX};
use signal_graph::{CompositeDef, GraphWarning};

use super::builder::Builder;

use super::locate::SourceMap;
use super::pattern::Pattern;
use super::reading::read_sources;

use super::{
    Diagnostic, INTERFACES, Library, LibraryComposite, LoadError, PROJECT_FILE, Project, Severity,
    SourceFile, device, include, library, locate, pattern, slot,
};

/// ADR 0042, 0043: what a corrected value's warning says of the file
/// holding it: `project.toml` keeps it until the parameter is written (a
/// commit, a restore, Save); a composite's file is never written for it, so
/// it is edited, or the composite vendored again.
pub(super) fn kept_until(file: &str, value: f64) -> String {
    if file == PROJECT_FILE {
        format!(" (the file keeps {value} until the parameter is written)")
    } else if library::is_library_file(file) {
        format!(" (the library's {file} keeps {value})")
    } else {
        format!(" ({file} keeps {value}: edit it, or vendor the composite again)")
    }
}

/// ADR 0043 §1: the parameters every connection of which is a constant (a
/// `std.const` whose `value` nothing modulates) whose sum, scales and base
/// included, lies outside the parameter's range, which clamps it. Only
/// what is certain is reported: a parameter with any other source, an
/// event source or a converter between is left alone.
pub(super) fn constants_beyond_range(plan: &signal_graph::ExecutionPlan) -> Vec<GraphWarning> {
    let instances: BTreeMap<&InstanceAddress, &signal_graph::PlanInstance> =
        plan.instances.iter().map(|i| (&i.address, i)).collect();
    let mut found = Vec::new();
    for (port, sources) in &plan.sources {
        let Some(target) = instances.get(&port.instance()) else {
            continue;
        };
        let Some(parameter) = target
            .descriptor
            .parameters
            .iter()
            .find(|p| p.name == port.port())
        else {
            continue;
        };
        let mut sum = 0.0;
        let mut constant = !sources.is_empty();
        for source in sources {
            let from = instances.get(&source.from.instance());
            let value = from
                .filter(|_| source.shape == signal_core::PortShape::Signal)
                .filter(|i| i.type_name == "std.const")
                .filter(|i| {
                    signal_core::PortAddress::new(&i.address, "value")
                        .is_ok_and(|v| plan.sources.get(&v).is_none_or(Vec::is_empty))
                })
                .and_then(|i| i.parameters.get("value"));
            match value {
                Some(value) => sum += value * source.scale,
                None => constant = false,
            }
        }
        let base = target
            .parameters
            .get(parameter.name)
            .copied()
            .unwrap_or(parameter.default);
        let effective = match parameter.combine {
            signal_core::Combine::Add => base + sum,
            signal_core::Combine::Multiply => base * sum,
            signal_core::Combine::Replace => sum,
        };
        let range = parameter.range;
        if constant && effective.is_finite() && !(range.min <= effective && effective <= range.max)
        {
            found.push(GraphWarning::ConstantBeyondRange {
                from: sources[0].from.clone(),
                to: port.clone(),
                effective,
                range,
            });
        }
    }
    found
}

impl Project {
    /// Loads the project folder `dir`: `project.toml` and every
    /// `composites/*.toml`, `patterns/*.toml` and `interfaces/*.toml`, and
    /// every project it includes (ADR 0035), each read and checked by the
    /// same rules in its own folder.
    pub fn load(dir: &Path) -> Result<Project, LoadError> {
        let files = read_sources(dir)?;
        let canonical = fs::canonicalize(dir).map_err(|error| LoadError::Io {
            path: dir.to_owned(),
            error,
        })?;
        let chain = [canonical.clone()];
        Project::assemble(files, Library::builtin(), Some(&canonical), &chain, &[])
            .map_err(LoadError::Invalid)
    }

    /// The addresses of every instance of composite `name` in the project
    /// (`/drums/kick`), sorted.
    pub fn instances_of(&self, name: &str) -> Vec<String> {
        let by_name: BTreeMap<&str, &CompositeDef> = self
            .composites
            .iter()
            .map(|c| (c.name.as_str(), c))
            .collect();
        let mut found = Vec::new();
        let mut pending = vec![(&self.root, String::new(), 0usize)];
        while let Some((def, prefix, depth)) = pending.pop() {
            // A cycle does not plan; the depth only keeps this finite.
            if depth > by_name.len() {
                continue;
            }
            for instance in def.instances.iter().rev() {
                let address = format!("{prefix}/{}", instance.name);
                if let Some(inner) = by_name.get(instance.module.as_str()) {
                    if instance.module == name {
                        found.push(address.clone());
                    }
                    pending.push((inner, address, depth + 1));
                }
            }
        }
        found.sort();
        found
    }

    /// Loads a project from in-memory files: `project.toml` and any
    /// `composites/<name>.toml`, its `lib.<name>` references resolved in the
    /// built-in library.
    pub fn from_sources(files: Vec<SourceFile>) -> Result<Project, Vec<Diagnostic>> {
        Project::from_sources_with(files, Library::builtin())
    }

    /// [`from_sources`](Project::from_sources) for files of the project
    /// folder `dir` (as they are, or as an edit would leave them): the
    /// projects they include (ADR 0035) are found from `dir`, as
    /// [`load`](Project::load) finds them.
    pub fn from_sources_in(files: Vec<SourceFile>, dir: &Path) -> Result<Project, Vec<Diagnostic>> {
        Project::from_sources_in_with(files, Library::builtin(), dir)
    }

    /// [`from_sources_in`](Project::from_sources_in) with `library` as the
    /// library.
    pub(crate) fn from_sources_in_with(
        files: Vec<SourceFile>,
        library: &Library,
        dir: &Path,
    ) -> Result<Project, Vec<Diagnostic>> {
        Project::from_sources_planned(files, library, dir, &[])
    }

    /// [`from_sources_in_with`](Project::from_sources_in_with) with the
    /// sample files `planned` (path, bytes) read as if written.
    pub(crate) fn from_sources_planned(
        files: Vec<SourceFile>,
        library: &Library,
        dir: &Path,
        planned: &[(String, Vec<u8>)],
    ) -> Result<Project, Vec<Diagnostic>> {
        let canonical = fs::canonicalize(dir).map_err(|error| {
            vec![Diagnostic {
                severity: Severity::Error,
                file: PROJECT_FILE.to_owned(),
                line: 1,
                column: 1,
                message: format!(
                    "the project folder {} cannot be read: {error}",
                    dir.display()
                ),
            }]
        })?;
        let chain = [canonical.clone()];
        Project::assemble(files, library, Some(&canonical), &chain, planned)
    }

    /// [`from_sources`](Project::from_sources) with `library` as the library.
    /// Files in memory have no folder, so a project that includes another
    /// (ADR 0035) is refused here: [`load`](Project::load) it from its folder.
    pub fn from_sources_with(
        files: Vec<SourceFile>,
        library: &Library,
    ) -> Result<Project, Vec<Diagnostic>> {
        Project::assemble(files, library, None, &[], &[])
    }

    /// Loads a project from its files; `dir` is its canonical folder, where
    /// the projects it includes are found, and `chain` the canonical
    /// folders of the projects including it, outermost first, itself last
    /// (ADR 0035 §8: cycles and depth); `planned` sample files (path,
    /// bytes) are read as if written in `dir`.
    pub(super) fn assemble(
        mut files: Vec<SourceFile>,
        library: &Library,
        dir: Option<&Path>,
        chain: &[PathBuf],
        planned: &[(String, Vec<u8>)],
    ) -> Result<Project, Vec<Diagnostic>> {
        files.sort_by(|a, b| {
            (a.path != PROJECT_FILE, &a.path).cmp(&(b.path != PROJECT_FILE, &b.path))
        });
        if files.first().is_none_or(|f| f.path != PROJECT_FILE) {
            return Err(vec![Diagnostic {
                severity: Severity::Error,
                file: PROJECT_FILE.to_owned(),
                line: 1,
                column: 1,
                message: "the project folder has no project.toml".to_owned(),
            }]);
        }
        let interface_prefix = format!("{INTERFACES}/");
        let is_interface = |file: usize| {
            files
                .get(file)
                .is_some_and(|f| f.path.starts_with(&interface_prefix))
        };
        let no_templates = BTreeMap::new();
        let mut builder = Builder {
            files: &files,
            library,
            templates: &no_templates,
            diagnostics: Vec::new(),
        };
        let templates: BTreeMap<String, slot::Interface> = (1..files.len())
            .filter(|&file| is_interface(file))
            .filter_map(|file| builder.interface(file))
            .collect();
        let mut builder = Builder {
            files: &files,
            library,
            templates: &templates,
            diagnostics: builder.diagnostics,
        };
        let root = builder.project();
        let pattern_prefix = format!("{}/", pattern::PATTERNS);
        let is_pattern = |file: usize| {
            files
                .get(file)
                .is_some_and(|f| f.path.starts_with(&pattern_prefix))
        };
        let composites: Vec<_> = (1..files.len())
            .filter(|&file| !is_pattern(file) && !is_interface(file))
            .filter_map(|file| builder.composite(file))
            .collect();
        let patterns: BTreeMap<String, (usize, Pattern)> = (1..files.len())
            .filter(|&file| is_pattern(file))
            .filter_map(|file| builder.pattern(file))
            .collect();
        // Every pattern file there is, read or refused (its own errors say why).
        let pattern_names: BTreeSet<&str> = files
            .iter()
            .filter_map(|f| f.path.strip_prefix(&pattern_prefix)?.strip_suffix(".toml"))
            .collect();
        let Some((settings, mut root, mut root_spans)) = root else {
            return Err(builder.diagnostics);
        };
        // ADR 0056 §1: a sample pattern's WAV, read from the folder (a
        // project read without one has none: planning it says so).
        let mut patterns = patterns;
        if let Some(dir) = dir {
            // One WAV named by several patterns is decoded once, its table
            // shared (the review of 99b764b).
            let mut decoded: BTreeMap<String, Pattern> = BTreeMap::new();
            for (file, pattern) in patterns.values_mut() {
                let wav = pattern.file.as_ref().map(|(f, _)| f.clone());
                if let Some(done) = wav.as_ref().and_then(|w| decoded.get(w)) {
                    pattern.keep_sample(done, settings.sample_rate);
                    continue;
                }
                let read = pattern.read_sample(dir, settings.sample_rate, planned);
                if read.is_ok()
                    && let Some(wav) = wav
                {
                    decoded.insert(wav, pattern.clone());
                }
                if let Err(why) = read {
                    let offset = pattern.file.as_ref().map_or(0, |(_, at)| *at);
                    builder.error(*file, offset, why);
                }
            }
        }
        let mut composites = composites;
        let names: BTreeSet<&str> = composites.iter().map(|(c, _)| c.name.as_str()).collect();
        builder.check_pins(&root_spans, &names);
        builder.check_reserved(&root_spans);
        builder.check_patterns(&root_spans, &names, &pattern_names);
        builder.check_shadowing(&root_spans, &names);
        // ADR 0037, editable insides: a slot's own inside is that slot's only.
        let owners: BTreeMap<&str, &str> = composites
            .iter()
            .filter_map(|(c, s)| Some((c.name.as_str(), s.inside_of.as_deref()?)))
            .collect();
        builder.check_owners(&root_spans, "", &owners);
        for (def, spans) in &composites {
            builder.check_pins(spans, &names);
            builder.check_reserved(spans);
            builder.check_snapshot_files(spans);
            builder.check_patterns(spans, &names, &pattern_names);
            builder.check_shadowing(spans, &names);
            builder.check_owners(spans, &def.name, &owners);
        }

        // ADR 0038 §3: each discrete device slot's composite, one of the
        // project's own (so an include qualifies it as its own).
        for (instance, slot) in &root_spans.devices {
            if slot.ports.is_empty() {
                continue;
            }
            let def = device::discrete_composite(
                instance,
                &slot.ports,
                &slot.kind,
                slot.capture.is_some(),
            );
            let spans = locate::DefSpans {
                file: root_spans.file,
                devices: BTreeMap::new(),
                name: root_spans.name.clone(),
                instances_table: None,
                instances: BTreeMap::new(),
                connections: Vec::new(),
                exports: Vec::new(),
                category: None,
                description: None,
                inside_of: None,
                contents: BTreeMap::new(),
            };
            composites.push((def, spans));
        }

        // ADR 0035, 0037: the projects the files include or load, each
        // read and checked in its own folder.
        let mut content = include::Content::default();
        {
            let defs = std::iter::once((&mut root, &mut root_spans))
                .chain(composites.iter_mut().map(|(c, s)| (c, s)));
            content.load(defs, dir, chain, library, &mut builder.diagnostics, &files);
        }

        // ADR 0027 §4: the library composites the files reference,
        // transitively, read after the project's files (their diagnostics'
        // file indices follow the project's).
        let referenced = std::iter::once(&root).chain(composites.iter().map(|(c, _)| c));
        let mut combined = files.clone();
        combined.extend(library.closure(referenced));
        let mut builder = Builder {
            files: &combined,
            library,
            templates: &templates,
            diagnostics: builder.diagnostics,
        };
        let used: Vec<_> = (files.len()..combined.len())
            .filter_map(|file| builder.composite(file))
            .collect();
        for (def, spans) in &used {
            builder.check_library(def, spans);
        }
        if !builder.diagnostics.is_empty() {
            return Err(builder.diagnostics);
        }
        let library_sources = combined.split_off(files.len());
        let (composites, spans): (Vec<_>, Vec<_>) = composites.into_iter().chain(used).unzip();
        let spans = SourceMap {
            root: root_spans,
            composites: composites
                .iter()
                .map(|c: &CompositeDef| c.name.clone())
                .zip(spans)
                .collect(),
        };
        let (library, composites): (Vec<_>, Vec<_>) = composites
            .into_iter()
            .partition(|c| c.name.starts_with(LIBRARY_PREFIX));
        let library = library
            .into_iter()
            .zip(library_sources)
            .map(|(def, source)| LibraryComposite {
                name: def.name.clone(),
                hash: format!("{:016x}", signal_core::fnv1a64(source.text.as_bytes())),
                source,
                def,
            })
            .collect();
        let mut project = Project {
            name: settings.name,
            sample_rate: settings.sample_rate,
            seed: settings.seed,
            files,
            root,
            composites,
            library,
            patterns,
            spans,
            settings_at: (settings.sample_rate_at, settings.seed_at),
            content: include::Content::default(),
        };
        project.content = content;
        project.merge_included();
        Ok(project)
    }
}
