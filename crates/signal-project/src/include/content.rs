//! An included project loaded, its addresses under its instance.

use std::fs;
use std::path::{Path, PathBuf};

use signal_core::fnv1a64;
use signal_graph::{CompositeDef, ScopeDef};

use super::{Content, Entry, Included, MAX_DEPTH, folder_name, relative, reroot, root_name};
use crate::diagnostic::{Diagnostic, Severity};
use crate::library::Library;
use crate::locate::DefSpans;
use crate::{PROJECT_FILE, Project, SourceFile, is_project_path, read_sources};

impl Content {
    /// Reads every project the definitions `defs` (the root first) include
    /// or load into slots, and points their instances at the qualified
    /// roots. Problems are diagnostics in `files` (the project's own).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn load<'d>(
        &mut self,
        defs: impl Iterator<Item = (&'d mut CompositeDef, &'d mut DefSpans)>,
        dir: Option<&Path>,
        chain: &[PathBuf],
        library: &Library,
        diagnostics: &mut Vec<Diagnostic>,
        files: &[SourceFile],
    ) {
        self.dir = dir.map(Path::to_owned);
        for (def, spans) in defs {
            let file = spans.file;
            let error = |diagnostics: &mut Vec<Diagnostic>, offset: usize, message: String| {
                if let Some(source) = files.get(file) {
                    diagnostics.push(Diagnostic::at(
                        Severity::Error,
                        &source.path,
                        &source.text,
                        offset,
                        message,
                    ));
                }
            };
            let names: Vec<String> = spans.contents.keys().cloned().collect();
            for name in names {
                let Some(content) = spans.contents.get(&name).cloned() else {
                    continue;
                };
                let (written, at, slot) = match (&content.project, &content.slot) {
                    (Some((path, span)), _) => (path.clone(), span.start, false),
                    (None, Some(slot)) => match &slot.load {
                        Some((load, span)) if is_project_path(load) => {
                            (load.clone(), span.start, true)
                        }
                        _ => continue,
                    },
                    (None, None) => continue,
                };
                let Some(dir) = dir else {
                    error(
                        diagnostics,
                        at,
                        format!(
                            "{name}: `{written}`: a project read from files in memory cannot include another; load it from its folder"
                        ),
                    );
                    continue;
                };
                let path = Path::new(&written);
                if path.is_absolute()
                    && let Some(source) = files.get(file)
                {
                    self.warnings.push(Diagnostic::at(
                        Severity::Warning,
                        &source.path,
                        &source.text,
                        at,
                        format!(
                            "{name}: `{written}` is an absolute path: the project is not portable"
                        ),
                    ));
                }
                // ADR 0035 §7: a `.signal` include plays from its unpacked
                // copy.
                let archive = written.ends_with(".signal");
                let folder = if archive {
                    match crate::archive::unpacked_include(&dir.join(path)) {
                        Ok(folder) => folder,
                        Err(why) => {
                            error(
                                diagnostics,
                                at,
                                format!("{name}: `{written}` does not unpack: {why}"),
                            );
                            continue;
                        }
                    }
                } else {
                    dir.join(path)
                };
                let canonical = match fs::canonicalize(folder) {
                    Ok(canonical) if canonical.join(PROJECT_FILE).is_file() => canonical,
                    _ => {
                        error(
                            diagnostics,
                            at,
                            format!(
                                "{name}: `{written}` is not a project folder (no {PROJECT_FILE} there)"
                            ),
                        );
                        continue;
                    }
                };
                if let Some(start) = chain.iter().position(|p| *p == canonical) {
                    let mut cycle: Vec<String> =
                        chain[start..].iter().map(|p| folder_name(p)).collect();
                    cycle.push(folder_name(&canonical));
                    error(
                        diagnostics,
                        at,
                        format!(
                            "{name}: `{written}` includes a project that includes it: {}",
                            cycle.join(" → ")
                        ),
                    );
                    continue;
                }
                if chain.len() > MAX_DEPTH {
                    error(
                        diagnostics,
                        at,
                        format!(
                            "{name}: `{written}`: includes and project loads nest {MAX_DEPTH} deep at most"
                        ),
                    );
                    continue;
                }
                // A file of the include is named as the path was written:
                // relative to this folder, or absolute.
                let shown = if archive {
                    written.clone()
                } else if path.is_absolute() {
                    canonical.display().to_string()
                } else {
                    relative(dir, &canonical)
                };
                if !self.projects.contains_key(&canonical) {
                    match load_included(&canonical, chain, library) {
                        Ok(project) => {
                            self.projects.insert(
                                canonical.clone(),
                                Included {
                                    project: Box::new(project),
                                    shown: shown.clone(),
                                },
                            );
                        }
                        Err(found) => {
                            let count = found.len();
                            diagnostics.extend(reroot(&shown, found));
                            error(
                                diagnostics,
                                at,
                                format!(
                                    "{name}: `{written}` does not load ({count} problem{} in its files)",
                                    if count == 1 { "" } else { "s" }
                                ),
                            );
                            continue;
                        }
                    }
                }
                let Some(included) = self.projects.get(&canonical) else {
                    continue;
                };
                let project = &included.project;
                let id = canonical.display().to_string();
                // ADR 0035 §1: `set` keys name a top-level instance of the
                // included project.
                let mut set = Vec::new();
                let mut set_at = Vec::new();
                for (key, span, value) in &content.set {
                    let inner = key.split_once('.').map(|(i, _)| i);
                    let known = inner.is_some_and(|inner| {
                        project.root.instances.iter().any(|i| i.name == inner)
                    });
                    if known {
                        set.push((key.clone(), *value));
                        set_at.push((file, span.start));
                    } else {
                        error(
                            diagnostics,
                            span.start,
                            format!(
                                "{name}: `set` key `{key}` names no top-level instance's parameter of {} (`<instance>.<parameter>`)",
                                project.name
                            ),
                        );
                    }
                }
                // The copy is named by a hash of where its entry is written,
                // so no folder of this machine shows in a diagnostic.
                let variant = (!set.is_empty()).then(|| {
                    let owner = format!("{}\n{}", dir.display(), def.name);
                    format!(
                        "{}@{:016x}.{name}",
                        root_name(&id),
                        fnv1a64(owner.as_bytes())
                    )
                });
                let module = variant.clone().unwrap_or_else(|| root_name(&id));
                let seed = content
                    .seed
                    .as_ref()
                    .map_or(project.seed, |(seed, _)| *seed);
                if let Some(instance) = def.instances.iter_mut().find(|i| i.name == name) {
                    instance.module = module.clone();
                    instance.scope = Some(ScopeDef { seed: Some(seed) });
                }
                if let Some(instance) = spans.instances.get_mut(&name) {
                    instance.module = module;
                }
                if let Some(content) = spans.contents.get_mut(&name) {
                    content.included = Some(canonical.clone());
                }
                self.entries.push(Entry {
                    def: def.name.clone(),
                    instance: name.clone(),
                    written,
                    canonical,
                    seed,
                    slot,
                    set,
                    set_at,
                    variant,
                });
            }
        }
    }
}

/// Loads the project in `canonical`, included from the end of `chain`, and
/// qualifies it.
fn load_included(
    canonical: &Path,
    chain: &[PathBuf],
    library: &Library,
) -> Result<Project, Vec<Diagnostic>> {
    let files = read_sources(canonical).map_err(|error| {
        vec![Diagnostic {
            severity: Severity::Error,
            file: PROJECT_FILE.to_owned(),
            line: 1,
            column: 1,
            message: error.to_string(),
        }]
    })?;
    let mut chain = chain.to_vec();
    chain.push(canonical.to_owned());
    let mut project = Project::assemble(files, library, Some(canonical), &chain, &[])?;
    project.qualify(&canonical.display().to_string());
    Ok(project)
}
