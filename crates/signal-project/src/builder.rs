//! The files parsed into definitions, with what each may hold checked.

use std::collections::{BTreeMap, BTreeSet};

use signal_core::LIBRARY_PREFIX;
use signal_graph::CompositeDef;
use toml::Spanned;

use super::definition::definition;

use super::locate::{DefSpans, ExportKind};
use super::model::{CompositeFile, ProjectFile};
use super::pattern::Pattern;

use super::{
    COMPOSITES, Diagnostic, INTERFACES, Library, Severity, SourceFile, inside, library, pattern,
    slot,
};

pub(super) fn push_unique(list: &mut Vec<Diagnostic>, diagnostic: Diagnostic) {
    if !list.contains(&diagnostic) {
        list.push(diagnostic);
    }
}

/// Whether `name` is `[a-z][a-z0-9_]*`.
pub(super) fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// `[project]` after checks.
pub(super) struct Settings {
    pub(super) name: String,
    pub(super) sample_rate: u32,
    /// The byte offset of the `sample_rate` value in `project.toml` (0 if absent).
    pub(super) sample_rate_at: usize,
    pub(super) seed: u64,
    /// The byte offset of the `seed` value in `project.toml` (0 if absent).
    pub(super) seed_at: usize,
}

/// Parses files into definitions and span tables, collecting diagnostics.
pub(super) struct Builder<'f> {
    pub(super) files: &'f [SourceFile],
    pub(super) library: &'f Library,
    /// The project's interface templates (ADR 0037 §3), by name.
    pub(super) templates: &'f BTreeMap<String, slot::Interface>,
    pub(super) diagnostics: Vec<Diagnostic>,
}

impl Builder<'_> {
    pub(super) fn error(&mut self, file: usize, offset: usize, message: String) {
        if let Some(source) = self.files.get(file) {
            self.diagnostics.push(Diagnostic::at(
                Severity::Error,
                &source.path,
                &source.text,
                offset,
                message,
            ));
        }
    }

    pub(super) fn parse<T: serde::de::DeserializeOwned>(&mut self, file: usize) -> Option<T> {
        let text = &self.files.get(file)?.text;
        match toml::from_str(text) {
            Ok(value) => Some(value),
            Err(error) => {
                let offset = error.span().map_or(0, |s| s.start);
                self.error(file, offset, error.message().trim().to_owned());
                None
            }
        }
    }

    /// M2.7-2: a `gpu` pin is a device id or index on a primitive instance;
    /// a composite cannot export a parameter named `gpu` (the key is
    /// reserved in instance tables).
    pub(super) fn check_pins(&mut self, def: &DefSpans, composites: &BTreeSet<&str>) {
        for (name, instance) in &def.instances {
            let Some((pin, span)) = &instance.gpu else {
                continue;
            };
            if pin.is_empty() {
                self.error(
                    def.file,
                    span.start,
                    format!("{name}: `gpu` is empty; give a device id or index (`signal devices --compute`)"),
                );
            } else if composites.contains(instance.module.as_str()) {
                self.error(
                    def.file,
                    span.start,
                    format!(
                        "{name}: `gpu` pins a primitive instance; `{}` is a composite: pin the instances inside it",
                        instance.module
                    ),
                );
            }
        }
        for export in &def.exports {
            if export.kind == ExportKind::Parameter && export.name == "gpu" {
                self.error(
                    def.file,
                    export.key.start,
                    "a composite cannot export a parameter named `gpu`: the key is reserved in instance tables".to_owned(),
                );
            }
        }
    }

    /// ADR 0035 §1, ADR 0037 §2: the instance keys `module`, `project`,
    /// `seed`, `set`, `slot`, `load`, `map` and `snapshot_exclude` (ADR 0041)
    /// are reserved, so no
    /// composite or project may export a parameter of those names (`gpu`
    /// and `pattern` are checked with their own rules).
    pub(super) fn check_reserved(&mut self, def: &DefSpans) {
        const RESERVED: [&str; 10] = [
            "module",
            "project",
            "seed",
            "set",
            "slot",
            "load",
            "map",
            "snapshot_exclude",
            "device",
            "render",
        ];
        for export in &def.exports {
            if export.kind == ExportKind::Parameter && RESERVED.contains(&export.name.as_str()) {
                self.error(
                    def.file,
                    export.key.start,
                    format!(
                        "a composite or project cannot export a parameter named `{}`: the key is reserved in instance tables",
                        export.name
                    ),
                );
            }
        }
    }

    /// ADR 0041: `snapshot_exclude` says which controls of the project go
    /// into its snapshots, so it belongs in `project.toml` only: in a
    /// composite's file it would name parameters of every instance of it.
    pub(super) fn check_snapshot_files(&mut self, def: &DefSpans) {
        for (name, instance) in &def.instances {
            if let Some((_, span)) = instance.snapshot_exclude.first() {
                self.error(
                    def.file,
                    span.start,
                    format!(
                        "{name}: `snapshot_exclude` belongs in project.toml (it says which of the project's controls go into its snapshots)"
                    ),
                );
            }
        }
    }

    /// ADR 0028 §3: `pattern` names a pattern file of the project, on a
    /// primitive instance; a composite cannot export a parameter named
    /// `pattern` (the key is reserved in instance tables).
    pub(super) fn check_patterns(
        &mut self,
        def: &DefSpans,
        composites: &BTreeSet<&str>,
        patterns: &BTreeSet<&str>,
    ) {
        for (name, instance) in &def.instances {
            let Some((pattern, span)) = &instance.pattern else {
                continue;
            };
            if composites.contains(instance.module.as_str()) {
                self.error(
                    def.file,
                    span.start,
                    format!(
                        "{name}: `pattern` gives a primitive instance its data; `{}` is a composite, which takes no pattern",
                        instance.module
                    ),
                );
            } else if !valid_name(pattern) {
                self.error(
                    def.file,
                    span.start,
                    format!(
                        "{name}: invalid pattern name `{pattern}`; names use a-z, 0-9, _ and start with a-z"
                    ),
                );
            } else if !patterns.contains(pattern.as_str()) {
                self.error(
                    def.file,
                    span.start,
                    format!(
                        "{name}: pattern `{pattern}`: {}/{pattern}.toml does not exist",
                        pattern::PATTERNS
                    ),
                );
            }
        }
        for export in &def.exports {
            if export.kind == ExportKind::Parameter && export.name == "pattern" {
                self.error(
                    def.file,
                    export.key.start,
                    "a composite cannot export a parameter named `pattern`: the key is reserved in instance tables".to_owned(),
                );
            }
        }
    }

    /// ADR 0027 §4: a project composite does not shadow a library one. A
    /// direct reference to `lib.x` where the project also has a composite
    /// `x` is an error naming both (references inside library composites do
    /// not count: `signal vendor` may copy one of their dependencies alone).
    pub(super) fn check_shadowing(&mut self, def: &DefSpans, composites: &BTreeSet<&str>) {
        for (name, instance) in &def.instances {
            let Some(bare) = instance.module.strip_prefix(LIBRARY_PREFIX) else {
                continue;
            };
            if composites.contains(bare) && self.library.get(bare).is_some() {
                self.error(
                    def.file,
                    instance.module_span.start,
                    format!(
                        "{name}: `{LIBRARY_PREFIX}{bare}` is a library composite, and composites/{bare}.toml is a project composite named like it; a project composite may not shadow a library one: use `{bare}` (the project's) or rename composites/{bare}.toml"
                    ),
                );
            }
        }
    }

    /// ADR 0037, editable insides: a composite whose `inside_of` names a
    /// slot is that slot's own inside, loaded by it alone: by another slot,
    /// or as a plain instance's module, it is an error at the reference (so
    /// an edit of it changes that slot only). `level` is `def`'s (`""`: the
    /// top level).
    pub(super) fn check_owners(
        &mut self,
        def: &DefSpans,
        level: &str,
        owners: &BTreeMap<&str, &str>,
    ) {
        for (name, content) in &def.contents {
            let Some((load, span)) = content.slot.as_ref().and_then(|s| s.load.as_ref()) else {
                continue;
            };
            if let Some(owner) = owners.get(load.as_str())
                && *owner != inside::owner(level, name)
            {
                self.error(
                    def.file,
                    span.start,
                    format!(
                        "{name}: `{load}` is the own inside of slot `{owner}` (its `inside_of`): only that slot loads it. To give it to this slot, set its `inside_of` to `\"{}\"`; a copy of the file needs its own name and that marker changed too",
                        inside::owner(level, name)
                    ),
                );
            }
        }
        for (name, instance) in &def.instances {
            if def.contents.get(name).is_some_and(|c| c.slot.is_some()) {
                continue;
            }
            if let Some(owner) = owners.get(instance.module.as_str()) {
                self.error(
                    def.file,
                    instance.module_span.start,
                    format!(
                        "{name}: `{}` is the own inside of slot `{owner}` (its `inside_of`): only that slot loads it. To use it here, remove its `inside_of` (it is then an ordinary composite) or copy the file under another name without it",
                        instance.module
                    ),
                );
            }
        }
    }

    /// ADR 0027 §4: a library composite uses `std.*` and `lib.*` modules
    /// only, never a project composite, and takes no `gpu` pin or `pattern`
    /// (both name things of a project or a machine); it declares its
    /// category and gives a description.
    pub(super) fn check_library(&mut self, def: &CompositeDef, spans: &DefSpans) {
        if spans.category.is_none() {
            self.error(
                spans.file,
                spans.name.start,
                format!("library composite `{}` declares no `category`", def.name),
            );
        }
        if spans.description.is_none() {
            self.error(
                spans.file,
                spans.name.start,
                format!("library composite `{}` gives no `description`", def.name),
            );
        }
        for (name, instance) in &spans.instances {
            let module = instance.module.as_str();
            if !module.starts_with("std.") && !module.starts_with(LIBRARY_PREFIX) {
                self.error(
                    spans.file,
                    instance.module_span.start,
                    format!(
                        "{name}: `{module}`: the library composite `{}` may use std.* and {LIBRARY_PREFIX}* modules only, never a project composite",
                        def.name
                    ),
                );
            }
            for (key, value) in [("gpu", &instance.gpu), ("pattern", &instance.pattern)] {
                if let Some((_, span)) = value {
                    self.error(
                        spans.file,
                        span.start,
                        format!(
                            "{name}: a library composite takes no `{key}`: it names something of a project or a machine"
                        ),
                    );
                }
            }
            if let Some((_, span)) = instance.snapshot_exclude.first() {
                self.error(
                    spans.file,
                    span.start,
                    format!(
                        "{name}: a library composite takes no `snapshot_exclude`: it says which of a project's controls go into its snapshots, in project.toml"
                    ),
                );
            }
        }
    }

    /// An interface template file (ADR 0037 §3): its name and interface.
    pub(super) fn interface(&mut self, file: usize) -> Option<(String, slot::Interface)> {
        let source = self.files.get(file)?;
        let stem = source
            .path
            .strip_prefix(&format!("{INTERFACES}/"))
            .and_then(|p| p.strip_suffix(".toml"))
            .unwrap_or(&source.path)
            .to_owned();
        match slot::parse_interface(&source.text, &stem, false) {
            Ok(interface) => Some((stem, interface)),
            Err(problems) => {
                for (offset, message) in problems {
                    self.error(file, offset, message);
                }
                None
            }
        }
    }

    /// A pattern file (ADR 0028 §1–2): its name and what it holds.
    pub(super) fn pattern(&mut self, file: usize) -> Option<(String, (usize, Pattern))> {
        let source = self.files.get(file)?;
        let stem = source
            .path
            .strip_prefix(&format!("{}/", pattern::PATTERNS))
            .and_then(|p| p.strip_suffix(".toml"))
            .unwrap_or(&source.path)
            .to_owned();
        if !valid_name(&stem) {
            self.error(
                file,
                0,
                format!(
                    "invalid pattern name `{stem}`; a pattern file is patterns/<name>.toml, and names use a-z, 0-9, _ and start with a-z"
                ),
            );
            return None;
        }
        match pattern::parse(&source.text) {
            Ok(parsed) => Some((stem, (file, parsed))),
            Err(problems) => {
                for (offset, message) in problems {
                    self.error(file, offset, message);
                }
                None
            }
        }
    }

    pub(super) fn schema_version(&mut self, file: usize, version: &Spanned<i64>) {
        if *version.get_ref() != 1 {
            self.error(
                file,
                version.span().start,
                format!(
                    "unsupported schema_version {}; this version of Signal reads 1",
                    version.get_ref()
                ),
            );
        }
    }

    pub(super) fn project(&mut self) -> Option<(Settings, CompositeDef, DefSpans)> {
        let parsed: ProjectFile = self.parse(0)?;
        self.schema_version(0, &parsed.schema_version);
        let sample_rate = parsed.project.sample_rate;
        if *sample_rate.get_ref() == 0 {
            self.error(
                0,
                sample_rate.span().start,
                "sample_rate must be at least 1".to_owned(),
            );
        }
        let seed = parsed.project.seed;
        let settings = Settings {
            name: parsed.project.name,
            sample_rate_at: sample_rate.span().start,
            sample_rate: sample_rate.into_inner(),
            seed_at: seed.span().start,
            seed: seed.into_inner(),
        };
        let templates = self.templates;
        let (def, spans, problems) = definition(
            0,
            String::new(),
            0..0,
            parsed.instances,
            parsed.wiring,
            parsed.exports,
            templates,
        );
        for (offset, message) in problems {
            self.error(0, offset, message);
        }
        Some((settings, def, spans))
    }

    pub(super) fn composite(&mut self, file: usize) -> Option<(CompositeDef, DefSpans)> {
        let parsed: CompositeFile = self.parse(file)?;
        self.schema_version(file, &parsed.schema_version);
        let path = &self.files.get(file)?.path;
        // A library composite (`signal-lib:lib/<name>.toml`) is defined as
        // `lib.<name>`.
        let (folder, in_library) = match library::library_stem(path) {
            Some(_) => (library::LIBRARY_FOLDER, true),
            None => (COMPOSITES, false),
        };
        let stem = path
            .strip_prefix(&format!("{folder}/"))
            .and_then(|p| p.strip_suffix(".toml"))
            .unwrap_or(path)
            .to_owned();
        let name = parsed.composite.name;
        let name_span = name.span();
        let name = name.into_inner();
        // ADR 0027 §4: a project composite named as a library one.
        let shadowed = [name.as_str(), stem.as_str()]
            .into_iter()
            .filter_map(|n| n.strip_prefix(LIBRARY_PREFIX))
            .find(|bare| self.library.get(bare).is_some())
            .filter(|_| !in_library)
            .map(str::to_owned);
        if let Some(bare) = shadowed {
            self.error(
                file,
                name_span.start,
                format!(
                    "{path}: a project composite cannot be named `{LIBRARY_PREFIX}{bare}`: that is the library composite `{LIBRARY_PREFIX}{bare}`, which a project composite may not shadow; `signal vendor <project> {LIBRARY_PREFIX}{bare}` copies it into composites/{bare}.toml"
                ),
            );
            return None;
        }
        if !valid_name(&name) {
            self.error(
                file,
                name_span.start,
                format!(
                    "invalid composite name `{name}`; names use a-z, 0-9, _ and start with a-z"
                ),
            );
        } else if name != stem {
            self.error(
                file,
                name_span.start,
                format!("composite `{name}` must be defined in {folder}/{name}.toml, not {path}"),
            );
        }
        let defined = if in_library {
            format!("{LIBRARY_PREFIX}{name}")
        } else {
            name
        };
        let templates = self.templates;
        let (mut def, mut spans, problems) = definition(
            file,
            defined,
            name_span,
            parsed.instances,
            parsed.wiring,
            parsed.exports,
            templates,
        );
        def.seed = parsed.composite.seed;
        for (offset, message) in problems {
            self.error(file, offset, message);
        }
        spans.category = parsed
            .composite
            .category
            .map(|c| (c.get_ref().clone(), c.span()));
        spans.description = parsed.composite.description;
        // ADR 0037, editable insides: the slot it is the own inside of,
        // checked for its form only (an Unload keeps the file).
        spans.inside_of = parsed
            .composite
            .inside_of
            .as_ref()
            .map(|o| o.get_ref().clone());
        if let Some(owner) = parsed.composite.inside_of
            && (in_library || !inside::valid_owner(owner.get_ref()))
        {
            let message = if in_library {
                "a library composite is no slot's inside: `inside_of` is a project composite's"
                    .to_owned()
            } else {
                format!(
                    "invalid `inside_of` `{}`: a slot's name, `<slot>`, or `<composite>/<slot>`",
                    owner.get_ref()
                )
            };
            self.error(file, owner.span().start, message);
        }
        Some((def, spans))
    }
}
