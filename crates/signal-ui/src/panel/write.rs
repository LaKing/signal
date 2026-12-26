//! Control values written into the project's files.

use std::io;
use std::path::Path;

use signal_core::Registry;
use signal_graph::ExecutionPlan;
use signal_project::Project;
use signal_project::transaction::ProjectLock;

use super::{Panel, Target};

/// What the project took after a parameter was written into `project.toml`
/// ([`after_write`]).
pub enum Written {
    /// The running project took the written value: the written project's
    /// panel.
    Taken(Panel),
    /// The written project's panel; the running project could not take the
    /// value no port has (sent after a refused edit), for this reason.
    Refused(Panel, String),
    /// The running project could not take the written value, for this
    /// reason; the next reload applies the file.
    NotTaken(String),
    /// Nothing plays: the folder's panel and plan (whose instances hold the
    /// written values), or its diagnostics when it does not load.
    Stopped(Result<(Panel, ExecutionPlan), Vec<String>>),
}

/// After `value` was written for `parameter` of `instance` into the
/// `project.toml` of `dir` (the panel's release or reset, the protocol's
/// `commit`): the running project `current` takes the same edit, so when the
/// file watch reloads the written file the diff is empty and nothing is
/// applied twice. When the Controller refused it for some port (`sent`
/// false), the ports may hold anything sent before, so the running project
/// takes a value no port has in the file ([`Target::unlike`]): that reload's
/// diff then sends every port the file's value. Stopped, the folder is read
/// again ([`crate::app::load`]).
#[allow(clippy::too_many_arguments)]
pub fn after_write(
    current: Option<&mut Project>,
    dir: &Path,
    target: &Target,
    instance: &str,
    parameter: &str,
    value: Option<f64>,
    sent: bool,
    registry: &Registry,
) -> Written {
    after_write_all(
        current,
        dir,
        &[WriteEdit {
            target,
            instance,
            parameter,
            value,
            sent,
        }],
        registry,
    )
}

/// One parameter written into `project.toml` with others, as one change
/// ([`write_project_all`], [`after_write_all`]): a snapshot's restore.
#[derive(Clone, Copy, Debug)]
pub struct WriteEdit<'a> {
    /// The control.
    pub target: &'a Target,
    /// Its instance.
    pub instance: &'a str,
    /// Its parameter.
    pub parameter: &'a str,
    /// The value written (`None`: the key removed).
    pub value: Option<f64>,
    /// Whether the Controller took its live send for every port.
    pub sent: bool,
}

/// [`after_write`] for several parameters written as one change: the
/// running project takes every edit at once, each one whose live send was
/// refused as a value no port has.
pub fn after_write_all(
    current: Option<&mut Project>,
    dir: &Path,
    edits: &[WriteEdit<'_>],
    registry: &Registry,
) -> Written {
    let Some(current) = current else {
        return Written::Stopped(
            crate::app::load(dir, registry)
                .map(|(project, plan, _)| (Panel::new(&project, registry), plan)),
        );
    };
    let orders: Vec<Vec<&str>> = edits
        .iter()
        .map(|e| e.target.order.iter().map(String::as_str).collect())
        .collect();
    let written: Vec<(&str, &str, Option<f64>, &[&str])> = edits
        .iter()
        .zip(&orders)
        .map(|(e, order)| (e.instance, e.parameter, e.value, order.as_slice()))
        .collect();
    match current.with_parameters(&written) {
        // A rebuilt project that no longer plans is not taken: it would
        // leave an empty panel and a running project that cannot play.
        Ok(project) if let Err(found) = project.plan(registry) => Written::NotTaken(
            found
                .first()
                .map_or_else(|| "it does not plan".to_owned(), ToString::to_string),
        ),
        Ok(project) => {
            let panel = Panel::new(&project, registry);
            // Sent, or a single-valued range (every send was that value):
            // the written value; else one no port has.
            let unlikes: Vec<Option<f64>> = edits
                .iter()
                .map(|e| e.target.unlike(e.value).filter(|_| !e.sent))
                .collect();
            let running = if unlikes.iter().all(Option::is_none) {
                Ok(project)
            } else {
                let held: Vec<(&str, &str, Option<f64>, &[&str])> = written
                    .iter()
                    .zip(&unlikes)
                    .map(|(&(i, p, v, o), unlike)| (i, p, unlike.or(v), o))
                    .collect();
                current.with_parameters(&held)
            };
            match running {
                Ok(running) => {
                    *current = running;
                    Written::Taken(panel)
                }
                Err(error) => Written::Refused(panel, error.to_string()),
            }
        }
        Err(error) => Written::NotTaken(error.to_string()),
    }
}

/// Writes `value` for `parameter` of `instance` (`None`: removes the key)
/// into the `project.toml` of `dir` with `toml_edit`
/// ([`write_parameter`](signal_project::write_parameter)), keeping the rest of
/// the file as it was; `order` is the module's parameter order, for where a
/// new key goes. Atomic ([`write_file`]). Gives the file's text before and
/// after.
///
/// The edit is based on the file as read at the start. It is read, edited
/// and written under the project's writer lock (ADR 0040), and the file is
/// read once more just before the rename: one that no longer holds the text
/// the edit was based on is [`ProjectWriteError::Changed`], and nothing is
/// written. Under the lock that catches only a writer that takes none (an
/// editor). Unlocked (a volume without locks) it also catches another
/// Signal writer, except one renaming in the instant between that last read
/// and this rename: without a lock the two are not one step.
pub fn write_project(
    dir: &Path,
    instance: &str,
    parameter: &str,
    value: Option<f64>,
    order: &[&str],
) -> Result<(String, String), ProjectWriteError> {
    write_project_between(
        dir,
        &[(instance, parameter, value, order)],
        &|_, _| true,
        &mut || {},
    )
    .map(|(b, a, _)| (b, a))
}

/// [`write_project`] for several parameters at once, `(instance,
/// parameter, value, order)` each: one edit of the text, read, edited and
/// written under the writer lock as one change, compared just before its
/// rename (a snapshot's restore, ADR 0041). Nothing is written when any edit
/// fails.
pub fn write_project_all(
    dir: &Path,
    edits: &[(&str, &str, Option<f64>, &[&str])],
) -> Result<(String, String), ProjectWriteError> {
    write_project_between(dir, edits, &|_, _| true, &mut || {}).map(|(b, a, _)| (b, a))
}

/// [`write_project_all`] of the edits `keep` takes, decided from the text
/// read under the writer lock (`keep(values, index)`, the text parsed once), so the choice is made
/// on the version written over, not on a cached one: a snapshot's restore
/// writes only the values the file does not hold. Gives the texts before and
/// after and the indices written; nothing is written (and the lock is the
/// only step taken) when `keep` takes none.
pub fn write_project_chosen(
    dir: &Path,
    edits: &[(&str, &str, Option<f64>, &[&str])],
    keep: &dyn Fn(&signal_project::Parameters, usize) -> bool,
) -> Result<(String, String, Vec<usize>), ProjectWriteError> {
    write_project_between(dir, edits, keep, &mut || {})
}

/// [`write_project_all`], running `between` after the edit is made and
/// before the file is read again (a test interleaves another writer there).
pub(super) fn write_project_between(
    dir: &Path,
    edits: &[(&str, &str, Option<f64>, &[&str])],
    keep: &dyn Fn(&signal_project::Parameters, usize) -> bool,
    between: &mut dyn FnMut(),
) -> Result<(String, String, Vec<usize>), ProjectWriteError> {
    let lock = ProjectLock::acquire(dir).map_err(|e| lock_failed(dir, edits, &e))?;
    write_project_locked(dir, &lock, edits, keep, between)
}

/// [`write_project_chosen`] by a writer that takes the project's writer
/// lock itself (the host's, through its writer context): `lock` is what
/// taking it gave, and a failure to take it is reported as
/// [`write_project_chosen`] reports it.
pub fn write_project_chosen_under(
    dir: &Path,
    lock: io::Result<ProjectLock>,
    edits: &[(&str, &str, Option<f64>, &[&str])],
    keep: &dyn Fn(&signal_project::Parameters, usize) -> bool,
) -> Result<(String, String, Vec<usize>), ProjectWriteError> {
    let lock = lock.map_err(|e| lock_failed(dir, edits, &e))?;
    write_project_locked(dir, &lock, edits, keep, &mut || {})
}

/// The project's writer lock was not taken for `edits`: nothing written.
fn lock_failed(
    dir: &Path,
    edits: &[(&str, &str, Option<f64>, &[&str])],
    error: &io::Error,
) -> ProjectWriteError {
    ProjectWriteError::Failed(format!(
        "{} not written to {}: {error}",
        what_of(edits),
        dir.join(signal_project::PROJECT_FILE).display()
    ))
}

/// "out.gain was", or "3 parameters were", for an error.
fn what_of(edits: &[(&str, &str, Option<f64>, &[&str])]) -> String {
    match edits {
        [(instance, parameter, ..)] => format!("{instance}.{parameter} was"),
        _ => format!("{} parameters were", edits.len()),
    }
}

/// [`write_project_chosen`] by a writer that already holds the project's
/// writer `lock` (ADR 0040: never taken twice), so a restore writes its undo
/// snapshot and `project.toml` under one lock (ADR 0041 §7).
pub fn write_project_chosen_locked(
    dir: &Path,
    lock: &ProjectLock,
    edits: &[(&str, &str, Option<f64>, &[&str])],
    keep: &dyn Fn(&signal_project::Parameters, usize) -> bool,
) -> Result<(String, String, Vec<usize>), ProjectWriteError> {
    write_project_locked(dir, lock, edits, keep, &mut || {})
}

fn write_project_locked(
    dir: &Path,
    _lock: &ProjectLock,
    edits: &[(&str, &str, Option<f64>, &[&str])],
    keep: &dyn Fn(&signal_project::Parameters, usize) -> bool,
    between: &mut dyn FnMut(),
) -> Result<(String, String, Vec<usize>), ProjectWriteError> {
    use signal_project::transaction::replace_unchanged;
    let path = dir.join(signal_project::PROJECT_FILE);
    let what = what_of(edits);
    let failed = |error: String| {
        ProjectWriteError::Failed(format!("{what} not written to {}: {error}", path.display()))
    };
    let before =
        signal_project::read_regular_to_string(&path).map_err(|e| failed(e.to_string()))?;
    let read = signal_project::Parameters::read(&before);
    let kept: Vec<usize> = (0..edits.len()).filter(|&i| keep(&read, i)).collect();
    if kept.is_empty() {
        return Ok((before.clone(), before, kept));
    }
    let chosen: Vec<_> = kept.iter().filter_map(|&i| edits.get(i).copied()).collect();
    let after =
        signal_project::write_parameters(&before, &chosen).map_err(|e| failed(e.to_string()))?;
    between();
    let written = replace_unchanged(&path, Some(before.as_bytes()), after.as_bytes())
        .map_err(|e| failed(e.to_string()))?;
    if !written {
        return Err(ProjectWriteError::Changed(format!(
            "{what} not written to {}: {} changed while the value was \
             written (another writer); nothing was written",
            path.display(),
            signal_project::PROJECT_FILE
        )));
    }
    Ok((before, after, kept))
}

/// ADR 0046 §4 (phase 2): [`write_project_chosen_under`] for edits whose
/// instance keys may name an own inside's instance (`synth/vcf`), each
/// written into its file ([`signal_project::parameter_file`]): every file
/// read under the writer `lock`, edited, and replaced only while it still
/// holds the text read. Gives each file changed as `(path, before,
/// after)`. A file found changed stops the write there: the files before it
/// in the list are written.
pub fn write_files_under(
    dir: &Path,
    lock: io::Result<ProjectLock>,
    edits: &[(&str, &str, Option<f64>, &[&str])],
) -> Result<Vec<(String, String, String)>, ProjectWriteError> {
    use signal_project::transaction::replace_unchanged;
    let what = what_of(edits);
    let _lock = lock.map_err(|e| lock_failed(dir, edits, &e))?;
    let failed = |error: String| {
        ProjectWriteError::Failed(format!("{what} not written to {}: {error}", dir.display()))
    };
    let files = signal_project::read_sources(dir).map_err(|e| failed(e.to_string()))?;
    let changed =
        signal_project::write_parameters_in(&files, edits).map_err(|e| failed(e.to_string()))?;
    for (path, before, after) in &changed {
        let written = replace_unchanged(&dir.join(path), Some(before.as_bytes()), after.as_bytes())
            .map_err(|e| failed(e.to_string()))?;
        if !written {
            return Err(ProjectWriteError::Changed(format!(
                "{what} not written to {}: {path} changed while the value was written \
                 (another writer); nothing more was written",
                dir.display()
            )));
        }
    }
    Ok(changed)
}

/// Why [`write_project`] wrote nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectWriteError {
    /// `project.toml` changed between the read the edit was based on and
    /// the rename (another writer, or the person's editor): the protocol's
    /// `conflict`.
    Changed(String),
    /// Anything else (no lock within its wait, unreadable, not TOML, the
    /// write failed): `write-failed`.
    Failed(String),
}

impl ProjectWriteError {
    /// The UI protocol's error code for it.
    pub fn code(&self) -> &'static str {
        match self {
            ProjectWriteError::Changed(_) => "conflict",
            ProjectWriteError::Failed(_) => "write-failed",
        }
    }
}

impl std::fmt::Display for ProjectWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProjectWriteError::Changed(message) | ProjectWriteError::Failed(message) => {
                f.write_str(message)
            }
        }
    }
}

/// Writes `text` to `path` through a hidden staging file of this writer's
/// beside it (the watch ignores hidden files), synced, then renamed over
/// `path`, so a reader sees the old file or the new one
/// ([`signal_project::transaction::write_atomic`], ADR 0040). The staging
/// file is created exclusively under a name of its own (`O_EXCL`, which does
/// not follow a link), so nothing outside the folder is written, the renamed
/// file is a regular file, and another writer's staging file is never
/// removed or renamed. A caller that checks the file's version first holds
/// the project's [`signal_project::transaction::ProjectLock`] from the check
/// to the write.
pub fn write_file(path: &Path, text: &str) -> io::Result<()> {
    signal_project::transaction::write_atomic(path, text.as_bytes())
}
