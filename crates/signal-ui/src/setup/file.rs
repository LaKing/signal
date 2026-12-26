//! The Setup's file ([`SetupFile`]): saves keep what others wrote.

use std::path::{Path, PathBuf};
use std::{fs, io};

use super::{KEPT, Setup};

/// The Setup file as it was read, so that a save loses nothing it held
/// (review 2026-11-01): a file that did not read wholly (not TOML, another
/// version, a value replaced by its default) is kept beside it, as
/// `setup.toml.bad-<n>`, before the first save replaces it, and the save
/// says where; top-level keys this build does not know are written back
/// by every save; a file that exists but could not be read is never
/// replaced. Signal.app's host and window state save the Setup through it.
#[derive(Debug, Default)]
pub struct SetupFile {
    pub(super) path: PathBuf,
    /// The file's bytes, to keep before the first save, when it did not
    /// read wholly.
    original: Option<Vec<u8>>,
    /// The file exists and could not be read (why): never replaced.
    unread: Option<String>,
    /// The top-level keys this build does not know, as written.
    pub(super) unknown: toml::Table,
    /// The file as last read or saved, in the Setup's own form: a save
    /// merges what changed on disk since (another Signal, a hand edit)
    /// with what changed here.
    base: Option<toml::Table>,
}

impl SetupFile {
    /// Reads the Setup at `path` as [`Setup::load`] does, with what its
    /// saves must keep.
    pub fn load(path: &Path) -> (Setup, Vec<String>, SetupFile) {
        let mut file = SetupFile {
            path: path.to_owned(),
            ..SetupFile::default()
        };
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                file.base = Some(normal_form(&Setup::default(), &toml::Table::new()));
                return (Setup::default(), Vec::new(), file);
            }
            Err(error) => {
                let problem = format!("{}: {error}; using the default Setup", path.display());
                file.unread = Some(error.to_string());
                return (Setup::default(), vec![problem], file);
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let (setup, problems, unknown) = Setup::read_text(&text, path);
        // An unknown key is kept (its problem ends with KEPT): any other
        // problem dropped something the file held.
        if problems.iter().any(|p| !p.ends_with(KEPT)) || matches!(text, std::borrow::Cow::Owned(_))
        {
            file.original = Some(bytes);
        }
        file.base = Some(normal_form(&setup, &unknown));
        file.unknown = unknown;
        (setup, problems, file)
    }

    /// The Setup file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes `setup` atomically, with the unknown keys read. A setting
    /// changed in the file since it was read or saved here, and not here,
    /// is kept: the file's version replaces `setup`'s, so a save never
    /// undoes another Signal's or a hand edit (a setting changed in both
    /// takes `setup`'s). Before the first save of a file that did not read
    /// wholly, its bytes are kept as `<file>.bad-<n>` beside it, and so are
    /// those of an edit since that does not read: `Ok` lists the copies made
    /// (nothing is written when one fails). A file that could not be read is refused, never replaced.
    pub fn save(&mut self, setup: &mut Setup) -> Result<Vec<PathBuf>, String> {
        let path = self.path.clone();
        let not_saved =
            |why: String| format!("the Setup was not saved to {}: {why}", path.display());
        if let Some(why) = &self.unread {
            return Err(not_saved(format!(
                "it could not be read ({why}), so it is not replaced"
            )));
        }
        let mut kept = Vec::new();
        if let Some(bytes) = &self.original {
            kept.push(keep_copy(&self.path, bytes).map_err(|error| {
                not_saved(format!(
                    "its unread original could not be kept beside it ({error})"
                ))
            })?);
        }
        let original = self.original.take();
        let dir = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(dir).map_err(|error| not_saved(error.to_string()))?;
        // Two Signals saving at once: the second merges the first's file.
        let _lock = signal_project::transaction::ProjectLock::acquire(dir)
            .map_err(|error| not_saved(error.to_string()))?;
        // A hand edit since that does not read (a typo, half a save) is kept
        // beside the file, as one found at the start is (which it may still
        // be: kept once).
        if let Some(bytes) = self.merge_disk(setup)
            && original.as_ref() != Some(&bytes)
        {
            kept.push(keep_copy(&self.path, &bytes).map_err(|error| {
                not_saved(format!("its edit could not be kept beside it ({error})"))
            })?);
        }
        let text = with_unknown(setup.to_toml(), &self.unknown);
        signal_project::transaction::write_atomic(&path, text.as_bytes())
            .map_err(|error| not_saved(error.to_string()))?;
        self.base = Some(normal_form(setup, &self.unknown));
        Ok(kept)
    }

    /// Takes into `setup` (and the unknown keys) what the file changed
    /// since [`base`](SetupFile::base) and `setup` did not. Returns the
    /// file's bytes when they do not read wholly: nothing of them is taken.
    fn merge_disk(&mut self, setup: &mut Setup) -> Option<Vec<u8>> {
        let base = self.base.as_ref()?;
        let bytes = fs::read(&self.path).ok()?;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return Some(bytes);
        };
        let (on_disk, problems, unknown) = Setup::read_text(text, &self.path);
        if problems.iter().any(|p| !p.ends_with(KEPT)) {
            return Some(bytes);
        }
        let disk = normal_form(&on_disk, &unknown);
        if &disk == base {
            return None;
        }
        let ours = normal_form(setup, &self.unknown);
        let merged = toml::Table::from_iter(merge3(base, &ours, &disk));
        let merged_text = toml::to_string(&merged).ok()?;
        let (next, problems, unknown) = Setup::read_text(&merged_text, &self.path);
        if problems.iter().all(|p| p.ends_with(KEPT)) {
            *setup = next;
            self.unknown = unknown;
        }
        None
    }
}

/// `setup` with `unknown` as one TOML table, the form saves compare.
fn normal_form(setup: &Setup, unknown: &toml::Table) -> toml::Table {
    with_unknown(setup.to_toml(), unknown)
        .parse()
        .unwrap_or_default()
}

/// The three-way merge of tables `ours` and `theirs` from `base`, key by
/// key and into tables both changed: a key only one side changed takes
/// that side's value (absent: removed); one both changed takes `ours`.
fn merge3(
    base: &toml::Table,
    ours: &toml::Table,
    theirs: &toml::Table,
) -> Vec<(String, toml::Value)> {
    let keys: std::collections::BTreeSet<&String> = base
        .keys()
        .chain(ours.keys())
        .chain(theirs.keys())
        .collect();
    let mut merged = Vec::new();
    for key in keys {
        let (b, o, t) = (base.get(key), ours.get(key), theirs.get(key));
        let value = if o == b {
            t
        } else if t == b || o == t {
            o
        } else if let (Some(toml::Value::Table(o)), Some(toml::Value::Table(t))) = (o, t) {
            let empty = toml::Table::new();
            let b = b.and_then(toml::Value::as_table).unwrap_or(&empty);
            merged.push((
                key.clone(),
                toml::Value::Table(toml::Table::from_iter(merge3(b, o, t))),
            ));
            continue;
        } else {
            o
        };
        if let Some(value) = value {
            merged.push((key.clone(), value.clone()));
        }
    }
    merged
}

/// `text` (a Setup's TOML) with the keys of `unknown` it does not hold.
fn with_unknown(text: String, unknown: &toml::Table) -> String {
    if unknown.is_empty() {
        return text;
    }
    let Ok(mut table) = text.parse::<toml::Table>() else {
        return text;
    };
    for (key, value) in unknown {
        table.entry(key.clone()).or_insert_with(|| value.clone());
    }
    toml::to_string(&table).unwrap_or(text)
}

/// Writes `bytes` to the first free `<path>.bad-<n>` (from 1); its path.
fn keep_copy(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let mut name = path.as_os_str().to_owned();
    name.push(".bad-");
    for n in 1..=999u32 {
        let mut candidate = name.clone();
        candidate.push(n.to_string());
        let candidate = PathBuf::from(candidate);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut out) => {
                use std::io::Write;
                let written = out.write_all(bytes).and_then(|()| out.sync_all());
                if let Err(error) = written {
                    let _ = fs::remove_file(&candidate);
                    return Err(error);
                }
                return Ok(candidate);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("999 kept copies exist already"))
}
