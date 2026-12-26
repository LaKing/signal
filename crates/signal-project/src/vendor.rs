//! `signal vendor` (ADR 0027 §4): a library composite copied into a project's
//! `composites/`, where it is the project's own text (ADR 0009).
//!
//! The composite and every library composite it uses, transitively, are
//! copied: the first under `--as` or its name without `lib.`, the others under
//! their names without `lib.`. In the copies and in the project's own files
//! (`project.toml`, `composites/*.toml`), every reference to a copied
//! composite is rewritten from `lib.<name>` to its new name with `toml_edit`,
//! so nothing else in the text changes. Nothing is written unless every copy
//! has a free file name, every file parses and the project as it would be
//! left still loads (a copy named like a library composite the project still
//! uses is refused): an existing file is never overwritten. A dependency
//! whose file the project already has with exactly the copy's text (vendored
//! before) is kept; any other file of a copy's name refuses the whole
//! operation. The writes are all or nothing as far as the file system allows:
//! every file is first written under a temporary name, the new files are then
//! linked to their names (a link never replaces a file) and the project's
//! rewritten files renamed over theirs last; the project is loaded again from
//! disk, and on any failure the new files are removed and the originals
//! written back (never over an edit made meanwhile). [`write`] holds the
//! project's writer lock (ADR 0040) and first checks that the project's
//! files are still exactly those [`prepare`] read: a change meanwhile is a
//! conflict ([`VendorError::Changed`]), never overwritten. Instance names do not change, so the project's addresses,
//! random streams and canonical source order are the same, and it renders
//! bit-identically.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use signal_core::LIBRARY_PREFIX;

use crate::transaction::ProjectLock;
use crate::{Diagnostic, Library, LoadError, PROJECT_FILE, Project, SourceFile, read_sources};

mod prepare;
mod tap;
#[cfg(test)]
mod tests;

use prepare::linked_on_the_way;
pub use prepare::{prepare, prepare_include, prepare_slot, settle_reuse};
use tap::{Written, parse, replace};

/// What [`vendor`] wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vendored {
    /// The new composite files, by path relative to the project
    /// (`composites/<name>.toml`), in the order written.
    pub copied: Vec<String>,
    /// The dependencies already in the project with exactly the copy's
    /// text (vendored before), kept as they are.
    pub reused: Vec<String>,
    /// The project's files whose references were rewritten.
    pub rewritten: Vec<String>,
}

/// Why nothing was vendored.
#[derive(Debug)]
pub enum VendorError {
    /// The reference is not `lib.<name>` of a library composite.
    NotInLibrary(String),
    /// `--as` is not a composite name, or it is a dependency's name.
    InvalidName(String),
    /// A copy's file exists already (it is never overwritten).
    Exists(String),
    /// A file of the project or of the library does not parse.
    Syntax {
        /// Its path.
        path: String,
        /// The parser's message.
        message: String,
    },
    /// The project would not load after vendoring (nothing is written).
    Invalid(Vec<Diagnostic>),
    /// A file of the project changed after vendoring was prepared (it is
    /// never overwritten): its path.
    Changed(String),
    /// Reading or writing a file.
    Io {
        /// The path.
        path: PathBuf,
        /// The error.
        error: io::Error,
    },
}

impl fmt::Display for VendorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VendorError::NotInLibrary(reference) => write!(
                f,
                "`{reference}` is not a library composite (`signal modules` lists them as {LIBRARY_PREFIX}<name>)"
            ),
            VendorError::InvalidName(message) => f.write_str(message),
            VendorError::Exists(path) => write!(
                f,
                "{path} exists; vendoring never overwrites a file (give another name with --as, or rename the project's composite)"
            ),
            VendorError::Syntax { path, message } => write!(f, "{path} does not parse: {message}"),
            VendorError::Invalid(diagnostics) => {
                write!(
                    f,
                    "vendoring would leave a project that does not load; nothing was written"
                )?;
                for diagnostic in diagnostics {
                    write!(f, "\n{diagnostic}")?;
                }
                Ok(())
            }
            VendorError::Changed(path) => write!(
                f,
                "{path} changed after vendoring was prepared; nothing was vendored (prepare again from the files as they are now)"
            ),
            VendorError::Io { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for VendorError {}

/// Copies the library composite `reference` (`lib.<name>`) and the library
/// composites it uses into the project folder `dir`, the first as `name`
/// (default: its name without `lib.`), and rewrites the project's references
/// to them: [`prepare`], then [`write`].
pub fn vendor(
    dir: &Path,
    reference: &str,
    name: Option<&str>,
    library: &Library,
) -> Result<Vendored, VendorError> {
    write(dir, prepare(dir, reference, name, library)?, library)
}

/// What vendoring would write, checked and not written yet (`signal ui`'s
/// `vendor` message checks it again as an edit of the running project before
/// it [`write`]s).
#[derive(Debug)]
pub struct Prepared {
    copies: Vec<(String, String)>,
    edits: Vec<(String, String)>,
    reused: Vec<String>,
    files: Vec<SourceFile>,
    loaded_before: bool,
    /// The WAVs the copied sample patterns read (ADR 0056), new files.
    samples: Vec<(String, Vec<u8>)>,
}

impl Prepared {
    /// Files to write by [`write`]'s all-or-nothing writer: `copies` new
    /// (never over an existing file), `edits` replacing the project's own
    /// files as `files` (read now) hold them; checked to load if the
    /// project loaded before. For copies made elsewhere (ADR 0051 §10: a
    /// Stack imported) from the project in `source`, whose sample files
    /// come too ([`carry_samples`](Prepared::carry_samples), `prefix`).
    pub fn new(
        dir: &Path,
        copies: Vec<(String, String)>,
        edits: Vec<(String, String)>,
        (source, prefix): (&Path, &str),
        library: &Library,
    ) -> Result<Prepared, VendorError> {
        let files = project_sources(dir)?;
        for (path, _) in &copies {
            if dir.join(path).exists() {
                return Err(VendorError::Exists(path.clone()));
            }
        }
        let loaded_before = Project::from_sources_in_with(files.clone(), library, dir).is_ok();
        let mut prepared = Prepared {
            copies,
            edits,
            reused: Vec::new(),
            files,
            loaded_before,
            samples: Vec::new(),
        };
        prepared.carry_samples(dir, source, prefix)?;
        if let Err(diagnostics) = prepared.check(dir, library) {
            return Err(VendorError::Invalid(diagnostics));
        }
        Ok(prepared)
    }

    /// Every file it would write (new and rewritten), relative to the project.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.copies
            .iter()
            .chain(&self.edits)
            .map(|(path, _)| path.as_str())
            .chain(self.samples.iter().map(|(path, _)| path.as_str()))
    }

    /// ADR 0056: the WAVs the sample patterns copied from the project in
    /// `source` read, copied too, each under its own path. One the project
    /// in `dir` has with the same bytes is shared; one it has with other
    /// bytes is copied as `<prefix>_<name>` beside it, and the copied
    /// patterns reading it rewritten. A pattern the project kept as its own
    /// (the same name and text) reads the project's WAV, so a WAV of other
    /// bytes under it refuses the copy.
    fn carry_samples(
        &mut self,
        dir: &Path,
        source: &Path,
        prefix: &str,
    ) -> Result<(), VendorError> {
        let mut moved: BTreeMap<String, String> = BTreeMap::new();
        for file in project_sources(source)? {
            if !file.path.starts_with("patterns/") {
                continue;
            }
            let Some(wav) = crate::sample_file(&file.text) else {
                continue;
            };
            // Kept: every copy reuses a pattern of the same name and text
            // (the review of 4d37bf8: decided by the pattern's own path,
            // never by another pattern of the same text).
            let kept = !self.copies.iter().any(|(path, _)| *path == file.path)
                && self
                    .files
                    .iter()
                    .any(|f| f.path == file.path && f.text == file.text);
            if moved.contains_key(&wav) && !kept {
                continue;
            }
            let bytes = read_sample(&source.join(&wav))?;
            let target = match holds(dir, &self.samples, &wav, &bytes)? {
                Some(true) => wav.clone(),
                Some(false) if kept => return Err(VendorError::Exists(wav)),
                None => {
                    self.samples.push((wav.clone(), bytes));
                    wav.clone()
                }
                Some(false) => {
                    let other = match wav.rsplit_once('/') {
                        Some((folder, name)) => format!("{folder}/{prefix}_{name}"),
                        None => format!("{prefix}_{wav}"),
                    };
                    match holds(dir, &self.samples, &other, &bytes)? {
                        Some(true) => {}
                        Some(false) => return Err(VendorError::Exists(other)),
                        None => self.samples.push((other.clone(), bytes)),
                    }
                    other
                }
            };
            moved.insert(wav, target);
        }
        for (path, text) in &mut self.copies {
            if !path.starts_with("patterns/") {
                continue;
            }
            let Some(target) = crate::sample_file(text).and_then(|wav| moved.get(&wav).cloned())
            else {
                continue;
            };
            if crate::sample_file(text).as_deref() != Some(target.as_str()) {
                let mut document = parse(path, text)?;
                if let Some(item) = document.get_mut("file") {
                    replace(item, &target);
                }
                *text = document.to_string();
            }
        }
        Ok(())
    }

    /// The project's files as they were read when it was prepared: what
    /// [`write`] checks they still are.
    pub fn before(&self) -> &[SourceFile] {
        &self.files
    }

    /// The project in `dir` as vendoring would leave it, loaded, its new
    /// sample files read as if written.
    fn check(&self, dir: &Path, library: &Library) -> Result<Project, Vec<Diagnostic>> {
        Project::from_sources_planned(self.after(), library, dir, &self.samples)
    }

    /// The project's files as vendoring would leave them.
    pub fn after(&self) -> Vec<SourceFile> {
        let mut after: Vec<SourceFile> = self
            .files
            .iter()
            .map(|file| {
                let edited = self.edits.iter().find(|(path, _)| *path == file.path);
                SourceFile {
                    path: file.path.clone(),
                    text: edited.map_or_else(|| file.text.clone(), |(_, text)| text.clone()),
                }
            })
            .collect();
        after.extend(self.copies.iter().map(|(path, text)| SourceFile {
            path: path.clone(),
            text: text.clone(),
        }));
        after
    }
}

/// Writes what [`prepare`] checked, all or nothing (see the module's notes),
/// holding the project's writer lock ([`ProjectLock`], ADR 0040) from the
/// conflict check to the last check of what was written. The project's files
/// must still be exactly those [`prepare`] read: any file changed, added or
/// removed meanwhile (an edit of `project.toml`, by Signal or a person) is a
/// [`VendorError::Changed`], and nothing is written.
pub fn write(dir: &Path, prepared: Prepared, library: &Library) -> Result<Vendored, VendorError> {
    let Prepared {
        copies,
        edits,
        reused,
        files,
        loaded_before,
        samples,
    } = prepared;
    let _lock = ProjectLock::acquire(dir).map_err(|error| VendorError::Io {
        path: dir.to_owned(),
        error,
    })?;
    unchanged(dir, &files)?;
    // Only the project's own files are written (review 2026-11-01): never
    // through a link, a linked `composites/` included. `signal ui`'s
    // `vendor` checks the same first; `signal vendor` relies on this.
    let sample_paths = samples.iter().map(|(path, _)| path);
    for path in copies
        .iter()
        .chain(edits.iter())
        .map(|(p, _)| p)
        .chain(sample_paths)
    {
        if let Some(linked) = linked_on_the_way(dir, path) {
            return Err(VendorError::Io {
                path: linked,
                error: io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "reached through a symbolic link: vendoring writes only the project's own files, and nothing was written",
                ),
            });
        }
    }
    let mut vendored = Vendored {
        copied: Vec::new(),
        reused,
        rewritten: Vec::new(),
    };
    let mut written = Written::new(dir);
    match written.apply(&copies, &edits, &files, &samples) {
        Ok(()) => {}
        Err(error) => {
            written.undo();
            return Err(error);
        }
    }
    // The project as it is now on disk must load if it loaded before (the
    // same check as above, on the files written).
    if loaded_before {
        let check = read_sources(dir)
            .ok()
            .map(|files| Project::from_sources_in_with(files, library, dir));
        if let Some(Err(diagnostics)) = check {
            written.undo();
            return Err(VendorError::Invalid(diagnostics));
        }
    }
    vendored.copied = copies
        .into_iter()
        .map(|(path, _)| path)
        .chain(samples.into_iter().map(|(path, _)| path))
        .collect();
    vendored.rewritten = edits.into_iter().map(|(path, _)| path).collect();
    Ok(vendored)
}

/// A sample's bytes, read for a copy.
fn read_sample(full: &Path) -> Result<Vec<u8>, VendorError> {
    crate::read_regular(full).map_err(|error| VendorError::Io {
        path: full.to_owned(),
        error,
    })
}

/// Whether `path` of the project in `dir`, or a sample already planned
/// there, holds `bytes` (`None`: the path is free).
fn holds(
    dir: &Path,
    planned: &[(String, Vec<u8>)],
    path: &str,
    bytes: &[u8],
) -> Result<Option<bool>, VendorError> {
    if let Some((_, planned)) = planned.iter().find(|(p, _)| p == path) {
        return Ok(Some(planned == bytes));
    }
    let full = dir.join(path);
    if !full.exists() {
        return Ok(None);
    }
    Ok(Some(read_sample(&full)? == bytes))
}

/// The project's files as [`read_sources`] reads them.
fn project_sources(dir: &Path) -> Result<Vec<SourceFile>, VendorError> {
    read_sources(dir).map_err(|error| match error {
        LoadError::Io { path, error } => VendorError::Io { path, error },
        LoadError::Invalid(diagnostics) => VendorError::Syntax {
            path: diagnostics
                .first()
                .map_or_else(|| PROJECT_FILE.to_owned(), |d| d.file.clone()),
            message: "the file is not UTF-8".to_owned(),
        },
    })
}

/// The conflict check: the project's files on disk are exactly `read`, the
/// files [`prepare`] judged (the same paths, the same text).
fn unchanged(dir: &Path, read: &[SourceFile]) -> Result<(), VendorError> {
    let now = project_sources(dir).map_err(|error| match error {
        VendorError::Syntax { path, .. } => VendorError::Changed(path),
        error => error,
    })?;
    let then: BTreeMap<&str, &str> = read
        .iter()
        .map(|f| (f.path.as_str(), f.text.as_str()))
        .collect();
    let now: BTreeMap<&str, &str> = now
        .iter()
        .map(|f| (f.path.as_str(), f.text.as_str()))
        .collect();
    match then
        .keys()
        .chain(now.keys())
        .find(|path| then.get(*path) != now.get(*path))
    {
        Some(path) => Err(VendorError::Changed((*path).to_owned())),
        None => Ok(()),
    }
}
