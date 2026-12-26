//! The folder watched for changes ([`ProjectWatcher`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

/// How often `--watch` polls a project folder.
pub const WATCH_INTERVAL_MS: u64 = 100;

/// Each file of a folder (relative path) with its modification time and length.
pub(super) type Snapshot = BTreeMap<PathBuf, (Option<SystemTime>, u64)>;

/// Notices changes to the files of a project folder by polling their
/// modification times and lengths (no file-system events, no new crates).
/// Only what a load reads is watched ([`WATCHED`], the top-level files and
/// the files the project names, [`assets`]), with the projects it includes
/// inside the folder: renders, sessions and other folders it holds cost a
/// poll nothing. Hidden files and folders are ignored.
pub struct ProjectWatcher {
    pub(super) dir: PathBuf,
    pub(super) last: Snapshot,
    /// ADR 0035 §7: the projects it includes inside its own folder (a
    /// folder, or a `.signal` file), by path in it.
    inside: Vec<PathBuf>,
    /// ADR 0035 §7: the folders of the projects it includes outside its own
    /// folder (`../studio`), each by the path the host reaches it by, as
    /// they were at the last poll.
    includes: Vec<(PathBuf, PathBuf, Snapshot)>,
}

impl ProjectWatcher {
    /// Watches `dir`, as it is now, and the folders of the projects it
    /// includes outside it.
    pub fn new(dir: &Path) -> io::Result<ProjectWatcher> {
        let (outside, inside) = include_folders(dir);
        let includes = outside
            .into_iter()
            .map(|(shown, folder)| {
                let files = snapshot(&folder, &[]).unwrap_or_default();
                (shown, folder, files)
            })
            .collect();
        Ok(ProjectWatcher {
            dir: dir.to_owned(),
            last: snapshot(dir, &inside)?,
            inside,
            includes,
        })
    }

    /// Whether every file of `changed` is presentation only
    /// ([`is_presentation`]) and none is one the project reads (a sample's
    /// WAV kept under `ui/`).
    pub fn presentation_only(&self, changed: &[PathBuf]) -> bool {
        let assets = assets(&self.dir);
        changed
            .iter()
            .all(|f| is_presentation(f) && !assets.contains(f))
    }

    /// Whether a file was added, removed or changed since the last poll.
    pub fn poll(&mut self) -> io::Result<bool> {
        Ok(!self.changes()?.is_empty())
    }

    /// The files (relative to the folder, in path order) added, removed or
    /// changed since the last poll: empty when nothing changed. A caller
    /// tells a change that can alter what plays from one that cannot with
    /// [`is_presentation`].
    pub fn changes(&mut self) -> io::Result<Vec<PathBuf>> {
        let now = snapshot(&self.dir, &self.inside)?;
        let mut changed: Vec<PathBuf> = now
            .iter()
            .filter(|(path, state)| self.last.get(*path) != Some(*state))
            .map(|(path, _)| path.clone())
            .chain(
                self.last
                    .keys()
                    .filter(|path| !now.contains_key(*path))
                    .cloned(),
            )
            .collect();
        // A changed definition may include another project: the folders
        // watched are read again (each one's files as they are now).
        let definition = |p: &Path| {
            p.as_os_str().is_empty()
                || p == Path::new(crate::PROJECT_FILE)
                || p.starts_with(crate::COMPOSITES)
        };
        // A project included inside the folder has its definitions under
        // its own root (`child/project.toml`; the review of 4d37bf8).
        let inside = &self.inside;
        let definition_here = |p: &Path| {
            definition(p)
                || inside
                    .iter()
                    .any(|root| p.strip_prefix(root).is_ok_and(definition))
        };
        if changed.iter().any(|p| definition_here(p)) {
            self.rediscover();
        }
        // ADR 0035 §7: an included project's files, by the path the host
        // reaches them by (`../studio/patterns/drums.toml`).
        let mut included_definition = false;
        for (shown, folder, last) in &mut self.includes {
            let now = snapshot(folder, &[]).unwrap_or_default();
            let found: Vec<PathBuf> = now
                .iter()
                .filter(|(path, state)| last.get(*path) != Some(*state))
                .map(|(path, _)| path.clone())
                .chain(last.keys().filter(|path| !now.contains_key(*path)).cloned())
                .collect();
            included_definition |= found.iter().any(|p| definition(p));
            changed.extend(found.into_iter().map(|path| under(shown, path)));
            *last = now;
        }
        // An include's own definition changed (the audit of 2026-11-14): it
        // may include another project, watched from now on.
        if included_definition {
            self.rediscover();
        }
        changed.sort();
        // A project included inside the folder from now on is watched from
        // the next poll, its files as they are then.
        self.last = now;
        Ok(changed)
    }

    /// The included folders read again ([`include_dirs`]), each known one
    /// keeping its last snapshot, a new one taken as it is now.
    fn rediscover(&mut self) {
        let known: BTreeMap<PathBuf, Snapshot> = self
            .includes
            .drain(..)
            .map(|(shown, _, files)| (shown, files))
            .collect();
        let (outside, inside) = include_folders(&self.dir);
        self.inside = inside;
        self.includes = outside
            .into_iter()
            .map(|(shown, folder)| {
                let files = known
                    .get(&shown)
                    .cloned()
                    .unwrap_or_else(|| snapshot(&folder, &[]).unwrap_or_default());
                (shown, folder, files)
            })
            .collect();
    }

    /// `file` (relative to the folder) as it is now, for [`accept`](Self::accept).
    pub fn stamp(&self, file: &Path) -> FileStamp {
        FileStamp(
            fs::symlink_metadata(self.dir.join(file))
                .ok()
                .filter(|metadata| metadata.is_file())
                .map(|metadata| (metadata.modified().ok(), metadata.len())),
        )
    }

    /// Takes `file` as `stamp` found it as already seen: for a write whose
    /// content the running project already holds, so the next
    /// [`poll`](Self::poll) does not report it. A change after the stamp, and
    /// every other file's, is still reported.
    pub fn accept(&mut self, file: &Path, stamp: FileStamp) {
        match stamp.0 {
            Some(state) => self.last.insert(file.to_owned(), state),
            None => self.last.remove(file),
        };
    }
}

/// Whether `file` (relative to the project folder) is presentation only: a
/// file under `ui/` (the panels, their styles and scripts, the schematic's
/// positions, the window layout). No load reads one, so a change to it
/// cannot change what plays: the live reload is not run for it (the UI is
/// still told). Every other file counts as one a load may read.
pub fn is_presentation(file: &Path) -> bool {
    file.starts_with("ui")
}

/// A project folder's files as [`ProjectWatcher`] sees them (each one's
/// modification time and length), less the presentation files
/// ([`is_presentation`]): equal states mean nothing a load reads changed in
/// between. For caching what a load gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderState(pub(super) Snapshot);

impl FolderState {
    /// `dir` as it is now, without its presentation files.
    pub fn read(dir: &Path) -> io::Result<FolderState> {
        let (outside, inside) = include_folders(dir);
        let mut files = snapshot(dir, &inside)?;
        let read = assets(dir);
        files.retain(|path, _| !is_presentation(path) || read.contains(path));
        // ADR 0035 §7: what a load reads of the projects it includes outside it.
        for (shown, folder) in outside {
            let read = assets(&folder);
            for (path, state) in snapshot(&folder, &[]).unwrap_or_default() {
                if !is_presentation(&path) || read.contains(&path) {
                    files.insert(under(&shown, path), state);
                }
            }
        }
        Ok(FolderState(files))
    }
}

/// A file's modification time and length as [`ProjectWatcher::stamp`] read them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp(pub(super) Option<(Option<SystemTime>, u64)>);

/// `path`, a file of the include the host reaches by `shown`, as the host
/// names it: `shown` itself for a `.signal` include's file (the empty path).
fn under(shown: &Path, path: PathBuf) -> PathBuf {
    if path.as_os_str().is_empty() {
        shown.to_owned()
    } else {
        shown.join(path)
    }
}

/// ADR 0035 §7: the folders of the projects `dir`'s project includes or
/// loads into slots, and theirs in turn, that lie outside `dir` (one inside
/// is watched with it), each with the path the host reaches it by
/// (`../studio`), at most [`crate::MAX_DEPTH`] deep, each folder once. A
/// `.signal` include outside `dir` names its file, watched as one (what it
/// holds is its own); a folder that does not exist names none.
pub fn include_dirs(dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    include_folders(dir).0
}

/// [`include_dirs`], and the projects included inside `dir` (a folder or
/// a `.signal` file), by path in it, sorted.
fn include_folders(dir: &Path) -> (Vec<(PathBuf, PathBuf)>, Vec<PathBuf>) {
    let Ok(root) = fs::canonicalize(dir) else {
        return (Vec::new(), Vec::new());
    };
    let mut found: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut inside: Vec<PathBuf> = Vec::new();
    let mut within = |canonical: &Path| {
        if let Ok(relative) = canonical.strip_prefix(&root)
            && !relative.as_os_str().is_empty()
            && !inside.iter().any(|p| p == relative)
        {
            inside.push(relative.to_owned());
        }
    };
    let mut seen = vec![root.clone()];
    let mut todo = vec![(PathBuf::new(), root.clone(), 0usize)];
    while let Some((shown, folder, depth)) = todo.pop() {
        if depth >= crate::MAX_DEPTH {
            continue;
        }
        let Ok(files) = crate::read_sources(&folder) else {
            continue;
        };
        for written in crate::included_paths(&files) {
            let Ok(canonical) = fs::canonicalize(folder.join(&written)) else {
                continue;
            };
            if canonical.is_file() {
                // A `.signal` include: its file is watched (outside `dir`),
                // and what it holds is its own.
                if !seen.contains(&canonical) && !canonical.starts_with(&root) {
                    found.push((shown.join(&written), canonical.clone()));
                }
                within(&canonical);
                seen.push(canonical);
                continue;
            }
            if seen.contains(&canonical) {
                continue;
            }
            seen.push(canonical.clone());
            let path = shown.join(&written);
            if !canonical.starts_with(&root) {
                found.push((path.clone(), canonical.clone()));
            }
            within(&canonical);
            todo.push((path, canonical, depth + 1));
        }
    }
    found.sort();
    inside.sort();
    (found, inside)
}

/// The folders of a project folder a load reads, and `ui/` (presentation,
/// [`is_presentation`]), each watched whole.
const WATCHED: [&str; 4] = [crate::COMPOSITES, crate::PATTERNS, crate::INTERFACES, "ui"];

/// The files a load of the project in `dir` reads outside its definitions,
/// by path in the folder: each sample pattern's WAV (ADR 0056 §1) and each
/// capture slot's render file (ADR 0038 §3).
fn assets(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = crate::read_regular_to_string(dir.join(crate::PROJECT_FILE))
        .map(|text| crate::render_paths(&text))
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    if let Ok(entries) = fs::read_dir(dir.join(crate::PATTERNS)) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "toml")
                && let Some(file) = sample_of(&path)
            {
                found.push(PathBuf::from(file));
            }
        }
    }
    found
}

/// [`crate::sample_file`] of the pattern file `path`, remembered by its
/// modification time and length, the watch's own test of a change: the
/// watch asks every poll, and parsing a large note pattern takes
/// milliseconds (the review of 4d37bf8).
fn sample_of(path: &Path) -> Option<String> {
    type Seen = BTreeMap<PathBuf, ((Option<SystemTime>, u64), Option<String>)>;
    static SEEN: std::sync::Mutex<Seen> = std::sync::Mutex::new(BTreeMap::new());
    let metadata = fs::metadata(path).ok()?;
    let stamp = (metadata.modified().ok(), metadata.len());
    let mut seen = SEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((at, file)) = seen.get(path)
        && *at == stamp
    {
        return file.clone();
    }
    let file = crate::read_regular_to_string(path)
        .ok()
        .and_then(|text| crate::sample_file(&text));
    seen.insert(path.to_owned(), (stamp, file.clone()));
    file
}

/// The files of the project in `dir` a load reads, each with its
/// modification time and length: the top-level files, the [`WATCHED`]
/// folders, its [`assets`], and the projects it includes `inside` it (by
/// path in it). A `.signal` file is itself, by the empty path.
fn snapshot(dir: &Path, inside: &[PathBuf]) -> io::Result<Snapshot> {
    let mut files = Snapshot::new();
    let metadata = fs::metadata(dir)?;
    if metadata.is_file() {
        files.insert(PathBuf::new(), (metadata.modified().ok(), metadata.len()));
        return Ok(files);
    }
    let hidden = |entry: &fs::DirEntry| entry.file_name().to_string_lossy().starts_with('.');
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        if !hidden(&entry) && !metadata.is_dir() {
            files.insert(
                PathBuf::from(entry.file_name()),
                (metadata.modified().ok(), metadata.len()),
            );
        }
    }
    let mut folders: Vec<PathBuf> = WATCHED.iter().map(|f| dir.join(f)).collect();
    while let Some(folder) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            if hidden(&entry) {
                continue;
            }
            let path = entry.path();
            let metadata = entry.metadata()?;
            if metadata.is_dir() {
                folders.push(path);
            } else {
                let relative = path.strip_prefix(dir).unwrap_or(&path).to_owned();
                files.insert(relative, (metadata.modified().ok(), metadata.len()));
            }
        }
    }
    for asset in assets(dir) {
        if let Ok(metadata) = fs::metadata(dir.join(&asset))
            && metadata.is_file()
        {
            files
                .entry(asset)
                .or_insert((metadata.modified().ok(), metadata.len()));
        }
    }
    for folder in inside {
        for (path, state) in snapshot(&dir.join(folder), &[]).unwrap_or_default() {
            files.insert(under(folder, path), state);
        }
    }
    Ok(files)
}
