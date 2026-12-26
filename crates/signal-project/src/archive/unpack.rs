//! An archive read and unpacked.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use zip::ZipArchive;

use super::{
    ARCHIVE_SLACK, ArchiveError, DIRECTORY, LIBRARY_COMMENT, Limits, PROJECT_COMMENT, REGULAR,
    SYMLINK, TYPE_BITS, io_error, valid_project_id, zip_error,
};
use crate::PROJECT_FILE;

/// What [`unpack`] wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unpacked {
    /// The files, by their `/`-separated path.
    pub files: Vec<String>,
    /// Their bytes together.
    pub bytes: u64,
    /// The library version the archive records ([`library_version`]).
    pub library_version: Option<String>,
}

/// The built-in library's version (the app's MAJOR.MINOR, ADR 0027 §4) that
/// the archive `bytes` records in its comment; `None` when it records none
/// (an archive packed before it was recorded, or by another tool).
pub fn library_version(bytes: &[u8]) -> Result<Option<String>, ArchiveError> {
    let archive = ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    Ok(comment_version(archive.comment()))
}

fn comment_version(comment: &[u8]) -> Option<String> {
    let comment = std::str::from_utf8(comment).ok()?;
    let line = comment.lines().next()?;
    let version = line.strip_prefix(LIBRARY_COMMENT)?.trim();
    (!version.is_empty()).then(|| version.to_owned())
}

/// The project id the archive `bytes` records in its comment
/// ([`pack_identified`](crate::archive::pack_identified)); `None` when it records none, or one that is not
/// [`valid_project_id`].
pub fn project_id(bytes: &[u8]) -> Result<Option<String>, ArchiveError> {
    let archive = ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    Ok(comment_project_id(archive.comment()))
}

pub(super) fn comment_project_id(comment: &[u8]) -> Option<String> {
    let comment = std::str::from_utf8(comment).ok()?;
    comment
        .lines()
        .filter_map(|line| line.strip_prefix(PROJECT_COMMENT))
        .map(str::trim)
        .find(|id| valid_project_id(id))
        .map(str::to_owned)
}

/// Why an entry's name is refused, if it is.
pub(super) fn check_name(name: &str) -> Result<(), ArchiveError> {
    let unsafe_path = || ArchiveError::UnsafePath(name.to_owned());
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    if trimmed.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.chars().any(char::is_control)
        || trimmed
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(unsafe_path());
    }
    Ok(())
}

/// [`unpack_with`] with [`Limits::DEFAULT`].
pub fn unpack(bytes: &[u8], into: &Path) -> Result<Unpacked, ArchiveError> {
    unpack_with(bytes, into, Limits::DEFAULT)
}

/// Unpacks the archive `bytes` into the folder `into`, which must not exist
/// or be empty. Every entry is checked first; a refusal, or a failure while
/// writing, leaves `into` as it was (removed if this made it).
pub fn unpack_with(bytes: &[u8], into: &Path, limits: Limits) -> Result<Unpacked, ArchiveError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(zip_error)?;
    if archive.len() > limits.entries {
        return Err(ArchiveError::TooManyEntries {
            count: archive.len(),
            max: limits.entries,
        });
    }
    // Pass 1: every entry's name, kind and declared size.
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    let mut declared = 0u64;
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(zip_error)?;
        let name = entry.name().to_owned();
        check_name(&name)?;
        let kind = entry.unix_mode().map_or(0, |mode| mode & TYPE_BITS);
        let directory = name.ends_with('/') || kind == DIRECTORY;
        match kind {
            SYMLINK => return Err(ArchiveError::Symlink(name)),
            0 | REGULAR | DIRECTORY => {}
            _ => return Err(ArchiveError::SpecialFile(name)),
        }
        if entry.encrypted() {
            return Err(ArchiveError::Encrypted(name));
        }
        let key = name.trim_end_matches('/').to_lowercase();
        if !seen.insert(key) {
            return Err(ArchiveError::Duplicate(name));
        }
        if !directory {
            declared = declared.saturating_add(entry.size());
            if declared > limits.bytes {
                return Err(ArchiveError::TooLarge { max: limits.bytes });
            }
            files.push((index, name));
        }
    }
    if !files.iter().any(|(_, name)| name == PROJECT_FILE) {
        return Err(ArchiveError::NoProjectFile);
    }
    let created = match fs::read_dir(into) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(ArchiveError::NotEmpty(into.to_owned()));
            }
            false
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(into).map_err(io_error(into))?;
            true
        }
        Err(error) => return Err(io_error(into)(error)),
    };
    // Pass 2: the files, never more bytes than the bound however the
    // entries' sizes were declared.
    let written = extract(&mut archive, &files, into, limits);
    if written.is_err() {
        if created {
            let _ = fs::remove_dir_all(into);
        } else if let Ok(entries) = fs::read_dir(into) {
            for entry in entries.flatten() {
                let _ = fs::remove_dir_all(entry.path()).or_else(|_| fs::remove_file(entry.path()));
            }
        }
    }
    written
}

fn extract(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    files: &[(usize, String)],
    into: &Path,
    limits: Limits,
) -> Result<Unpacked, ArchiveError> {
    let mut total = 0u64;
    for (index, name) in files {
        let path = into.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_error(parent))?;
        }
        let mut entry = archive.by_index(*index).map_err(zip_error)?;
        let mut out = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(io_error(&path))?;
        let room = limits.bytes - total;
        let copied = io::copy(&mut (&mut entry).take(room + 1), &mut out).map_err(|error| {
            match error.kind() {
                io::ErrorKind::InvalidData => {
                    ArchiveError::NotAnArchive(format!("{name}: {error}"))
                }
                _ => io_error(&path)(error),
            }
        })?;
        if copied > room {
            return Err(ArchiveError::TooLarge { max: limits.bytes });
        }
        total += copied;
    }
    Ok(Unpacked {
        files: files.iter().map(|(_, name)| name.clone()).collect(),
        bytes: total,
        library_version: comment_version(archive.comment()),
    })
}

/// The bytes of the archive at `path`; one larger than any archive within
/// [`Limits::DEFAULT`] could be is refused before it is read.
pub fn read_archive(path: &Path) -> Result<Vec<u8>, ArchiveError> {
    let length = fs::metadata(path).map_err(io_error(path))?.len();
    if length > Limits::DEFAULT.bytes + ARCHIVE_SLACK {
        return Err(ArchiveError::TooLarge {
            max: Limits::DEFAULT.bytes,
        });
    }
    fs::read(path).map_err(io_error(path))
}

/// Writes `bytes` to `path` atomically: to a hidden staging file of this
/// writer's beside it, synced, then renamed over it. A failure leaves the old
/// file as it was. The staging file is always a new one (created
/// exclusively, which never follows a link): an entry already at its name is
/// left alone and another name is taken ([`crate::transaction::stage`]).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ArchiveError> {
    crate::transaction::write_atomic(path, bytes).map_err(io_error(path))
}

/// A new folder of this process's under `parent`, named after `stem`.
pub fn unique_folder(parent: &Path, stem: &str) -> Result<PathBuf, ArchiveError> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    fs::create_dir_all(parent).map_err(io_error(parent))?;
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = parent.join(format!("{stem}-{}-{n}", std::process::id()));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error(&dir)(error)),
        }
    }
}
