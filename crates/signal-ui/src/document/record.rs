//! What tells which file a working folder is of.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use signal_project::archive;

use super::look;

/// What a working folder belongs to, written beside it (`<folder>.json`)
/// when it is made and after every save, removed with it: how the next open
/// of the file finds edits that were kept, or left by a crash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Record {
    /// The `.signal` file, its links resolved.
    pub(super) file: PathBuf,
    /// The SHA-256 of the file's bytes these edits were made on.
    pub(super) on_disk: String,
}

/// `<working><suffix>`, beside the working folder.
fn beside(working: &Path, suffix: &str) -> PathBuf {
    let mut name = working.file_name().unwrap_or_default().to_owned();
    name.push(suffix);
    working.with_file_name(name)
}

/// The record of the working folder `working`.
fn record_path(working: &Path) -> PathBuf {
    beside(working, ".json")
}

/// The file locked while the working folder is in use ([`hold_folder`]).
fn held_path(working: &Path) -> PathBuf {
    beside(working, ".open")
}

pub(super) fn resolved(file: &Path) -> PathBuf {
    fs::canonicalize(file).unwrap_or_else(|_| file.to_owned())
}

impl Record {
    pub(super) fn read(path: &Path) -> Option<Record> {
        let value: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        Some(Record {
            file: PathBuf::from(value.get("file")?.as_str()?),
            on_disk: value.get("sha256")?.as_str()?.to_owned(),
        })
    }

    /// Best effort: without it the folder is still kept, only not found
    /// again by itself.
    pub(super) fn write(&self, working: &Path) {
        let text = serde_json::json!({
            "file": self.file.to_string_lossy(),
            "sha256": self.on_disk,
        });
        let _ = archive::write_atomic(&record_path(working), text.to_string().as_bytes());
    }
}

/// Holds a working folder as in use, until dropped or the process ends
/// however it ends: a lock on a file beside it (the folder's own is the
/// project's writer lock, ADR 0040). Kept edits are never taken from a
/// Signal that still has them open. `None` when another holds it.
pub(super) fn hold_folder(working: &Path) -> Option<fs::File> {
    let held = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(held_path(working))
        .ok()?;
    held.try_lock().ok()?;
    Some(held)
}

/// Removes a working folder and its record.
pub(super) fn remove_working(working: &Path) {
    let _ = fs::remove_dir_all(working);
    let _ = fs::remove_file(record_path(working));
    let _ = fs::remove_file(held_path(working));
}

/// The working folders under `root` recorded as `file`'s, newest change
/// first, with when that was.
pub(super) fn kept_folders(file: &Path, root: &Path) -> Vec<(SystemTime, PathBuf, Record)> {
    let mut found: Vec<_> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter_map(|working| {
            let record = Record::read(&record_path(&working))?;
            if record.file != file {
                return None;
            }
            let changed = look(&working).into_iter().filter_map(|(_, _, at)| at).max();
            Some((changed.unwrap_or(SystemTime::UNIX_EPOCH), working, record))
        })
        .collect();
    found.sort_by(|a, b| (b.0, &b.1).cmp(&(a.0, &a.1)));
    found
}

/// How long ago, for a message: " from 5 minutes ago".
pub(super) fn ago(elapsed: Duration) -> String {
    let minutes = elapsed.as_secs() / 60;
    let (n, unit) = match minutes {
        0 => return " from a moment ago".to_owned(),
        1..60 => (minutes, "minute"),
        60..1440 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    format!(" from {n} {unit}{} ago", if n == 1 { "" } else { "s" })
}
