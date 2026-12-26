//! Project files (`.signal`, ADR 0025): a project folder as one zip, a
//! container for the same text files and panel assets, never a format of its
//! own (`docs/project-format.md` §10).
//!
//! [`pack`] takes what a project reads (`project.toml`, `composites/*.toml`,
//! `patterns/*.toml`, `interfaces/*.toml`, the files under `ui/`, `snapshots.toml`, and the capture slots' `render` WAV files, ADR 0038 §3) and nothing else, in sorted path order, deflated,
//! with a fixed timestamp and fixed permissions, so the same folder always
//! gives the same bytes. [`unpack`] checks every entry before it writes one:
//! relative paths only, regular files only, at most [`Limits::DEFAULT`]
//! entries and unpacked bytes, and `project.toml` at the root. A refused
//! archive leaves nothing behind, and the [`ArchiveError`] names the reason.
//!
//! The archive's comment records the built-in library's version (ADR 0027
//! §4) of the build that packed it, `signal-library <MAJOR.MINOR>`
//! ([`library_version`]): provenance only, never a refusal, and no file.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io::{self, Cursor, Read, Write};
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, System, ZipArchive, ZipWriter};

use crate::PROJECT_FILE;

mod embed;
mod folder;
#[cfg(test)]
mod tests;
mod unpack;

use embed::embedded_entries;
pub use embed::pack_embedded;
pub use folder::project_file_paths;
use folder::{inside_includes, outside_includes, project_files};
use unpack::check_name;
pub use unpack::{
    Unpacked, library_version, project_id, read_archive, unique_folder, unpack, unpack_with,
    write_atomic,
};

/// A project file's extension.
pub const EXTENSION: &str = "signal";

/// What the archive comment says before the library version.
const LIBRARY_COMMENT: &str = "signal-library ";

/// What the archive comment's second line says before the project id.
const PROJECT_COMMENT: &str = "project ";

/// The file type bits of a Unix mode.
const TYPE_BITS: u32 = 0o170_000;

const REGULAR: u32 = 0o100_000;

const DIRECTORY: u32 = 0o040_000;

const SYMLINK: u32 = 0o120_000;

/// The file Finder keeps a folder's custom icon in: hidden in Finder, never
/// a project's, and its name (a control character) is one no archive may
/// hold.
const FINDER_ICON: &str = "Icon\r";

/// An archive file larger than the unpacked bound by more than this is
/// refused before it is read.
const ARCHIVE_SLACK: u64 = 64 << 20;

/// The bounds reading enforces (`docs/project-format.md` §10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Entries in the archive, directories included.
    pub entries: usize,
    /// Bytes once unpacked, every file together.
    pub bytes: u64,
}

impl Limits {
    /// 10 000 entries and 1 GiB.
    pub const DEFAULT: Limits = Limits {
        entries: 10_000,
        bytes: 1 << 30,
    };
}

/// Why an archive was not written or not read.
#[derive(Debug)]
pub enum ArchiveError {
    /// Reading or writing a file.
    Io {
        /// The file.
        path: PathBuf,
        /// What failed.
        error: io::Error,
    },
    /// The folder has no `project.toml`, or the archive none at its root.
    NoProjectFile,
    /// The project includes projects from outside its folder (ADR 0035
    /// §13), which [`pack`] cannot hold ([`pack_embedded`] embeds them), or
    /// an embedded one's own outside includes: their paths as written.
    Includes(Vec<String>),
    /// Projects it includes that are not where it says: nothing to embed.
    Missing(Vec<String>),
    /// The bytes are not a zip archive (or one this reader cannot read).
    NotAnArchive(String),
    /// More entries than [`Limits::entries`].
    TooManyEntries {
        /// The archive's.
        count: usize,
        /// The bound.
        max: usize,
    },
    /// More unpacked bytes than [`Limits::bytes`].
    TooLarge {
        /// The bound.
        max: u64,
    },
    /// An entry's path is absolute, has `..`, `.` or an empty component, a
    /// backslash or a control character.
    UnsafePath(String),
    /// An entry, or a file in the folder, is a symbolic link.
    Symlink(String),
    /// An entry is a device file, a FIFO or another special file.
    SpecialFile(String),
    /// An entry is encrypted.
    Encrypted(String),
    /// Two entries name the same file (APFS does not tell case apart).
    Duplicate(String),
    /// A file name in the folder is not UTF-8.
    NotUtf8(PathBuf),
    /// The folder to unpack into exists and is not empty.
    NotEmpty(PathBuf),
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArchiveError::Io { path, error } => write!(f, "{}: {error}", path.display()),
            ArchiveError::NoProjectFile => write!(f, "no {PROJECT_FILE} at the project's root"),
            ArchiveError::Includes(paths) => write!(
                f,
                "the project includes projects from outside its folder ({}): pack it with --embed (ADR 0035 §13), or keep it as a folder",
                paths.join(", ")
            ),
            ArchiveError::Missing(paths) => write!(
                f,
                "it links projects that are not there ({}): put them back, or load others into their slots",
                paths.join(", ")
            ),
            ArchiveError::NotAnArchive(reason) => write!(f, "not a .signal archive: {reason}"),
            ArchiveError::TooManyEntries { count, max } => {
                write!(f, "{count} entries, more than the {max} allowed")
            }
            ArchiveError::TooLarge { max } => {
                write!(f, "more than {max} bytes once unpacked")
            }
            ArchiveError::UnsafePath(name) => {
                write!(f, "'{name}' is not a relative path inside the project")
            }
            ArchiveError::Symlink(name) => write!(f, "'{name}' is a symbolic link"),
            ArchiveError::SpecialFile(name) => {
                write!(f, "'{name}' is a device or other special file")
            }
            ArchiveError::Encrypted(name) => write!(f, "'{name}' is encrypted"),
            ArchiveError::Duplicate(name) => write!(f, "'{name}' is in the archive twice"),
            ArchiveError::NotUtf8(path) => write!(f, "{}: the name is not UTF-8", path.display()),
            ArchiveError::NotEmpty(path) => {
                write!(f, "{}: exists and is not empty", path.display())
            }
        }
    }
}

impl std::error::Error for ArchiveError {}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> ArchiveError + '_ {
    move |error| ArchiveError::Io {
        path: path.to_owned(),
        error,
    }
}

fn zip_error(error: zip::result::ZipError) -> ArchiveError {
    ArchiveError::NotAnArchive(error.to_string())
}

/// Whether `path` names a project file (`*.signal`).
pub fn is_project_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == EXTENSION)
}

/// The project folder `dir` as a `.signal` archive.
pub fn pack(dir: &Path) -> Result<Vec<u8>, ArchiveError> {
    pack_identified(dir, None)
}

/// Whether `id` is a project id: 32 lowercase hex digits (a name safe as a
/// folder's, since it comes from a file that may come from anywhere).
pub fn valid_project_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// [`pack`], its comment also recording the project id `id` (ADR 0038 §6,
/// amendment of 2026-11-01): the same entries, byte for byte, as [`pack`]
/// makes; only the comment differs. An id that is not
/// [`valid_project_id`] is left out.
pub fn pack_identified(dir: &Path, id: Option<&str>) -> Result<Vec<u8>, ArchiveError> {
    in_memory(&plain_entries(dir)?, id)
}

/// [`pack_identified`] (or [`pack_embedded`] when `embed`) written into a
/// staging file beside `file` ([`write_atomic`]'s), each file streamed into
/// it from the folder rather than held in memory, and the limits checked on
/// the files' sizes before anything is written (the review of 4d37bf8). The
/// caller renames it over `file` ([`Staged::replace`]); dropped, it is
/// removed.
///
/// [`Staged::replace`]: crate::transaction::Staged::replace
pub fn pack_staged(
    dir: &Path,
    id: Option<&str>,
    embed: bool,
    file: &Path,
) -> Result<crate::transaction::Staged, ArchiveError> {
    let entries = if embed {
        embedded_entries(dir)?
    } else {
        plain_entries(dir)?
    };
    check_entries(&entries)?;
    let staged = crate::transaction::stage_with(file, |out: &mut fs::File| {
        write_zip(&entries, id, io::BufWriter::new(out))
            .and_then(|w| {
                w.into_inner()
                    .map(drop)
                    .map_err(|e| io_error(file)(e.into_error()))
            })
            .map_err(|e| io::Error::other(e.to_string()))
    })
    .map_err(io_error(file))?;
    Ok(staged)
}

/// What an entry holds: a file of the folder, read as it is written, or
/// text rewritten here.
enum Content {
    File(PathBuf),
    Bytes(Vec<u8>),
}

/// [`pack_identified`]'s entries: the folder's files and its inside
/// includes', refused when it includes from outside.
fn plain_entries(dir: &Path) -> Result<Vec<(String, Content)>, ArchiveError> {
    let mut files = project_files(dir)?;
    let root = fs::canonicalize(dir).map_err(io_error(dir))?;
    files.extend(inside_includes(dir, &root)?);
    // ADR 0035 §13: an include outside the folder is not the folder's;
    // packing the folder alone would make an archive that does not load
    // ([`pack_embedded`] embeds it). One inside is packed at its path.
    let outside = outside_includes(dir, &root);
    if !outside.is_empty() {
        return Err(ArchiveError::Includes(outside));
    }
    Ok(files
        .into_iter()
        .map(|(name, path)| (name, Content::File(path)))
        .collect())
}

/// The bytes `content` holds: a file's length as the folder says now.
fn content_len(content: &Content) -> Result<u64, ArchiveError> {
    match content {
        Content::File(path) => Ok(fs::metadata(path).map_err(io_error(path))?.len()),
        Content::Bytes(bytes) => Ok(bytes.len() as u64),
    }
}

/// What [`unpack`] refuses, refused before anything is written: a name
/// [`check_name`] refuses, two names alike but for case, more than
/// [`Limits::DEFAULT`] (the entries' sizes, before any is read). So a save
/// never replaces a file with an archive that does not open.
fn check_entries(entries: &[(String, Content)]) -> Result<(), ArchiveError> {
    let limits = Limits::DEFAULT;
    if entries.len() > limits.entries {
        return Err(ArchiveError::TooManyEntries {
            count: entries.len(),
            max: limits.entries,
        });
    }
    let mut total = 0u64;
    let mut seen = BTreeSet::new();
    for (name, content) in entries {
        check_name(name)?;
        if !seen.insert(name.to_lowercase()) {
            return Err(ArchiveError::Duplicate(name.clone()));
        }
        total = total.saturating_add(content_len(content)?);
        if total > limits.bytes {
            return Err(ArchiveError::TooLarge { max: limits.bytes });
        }
    }
    Ok(())
}

/// The entries of a `.signal` document's folder: [`pack`]'s, or, when it
/// includes projects from outside, [`pack_embedded`]'s (a document is one
/// file, so what it links is copied into it when it is saved).
fn document_entries(dir: &Path) -> Result<Vec<(String, Content)>, ArchiveError> {
    match plain_entries(dir) {
        Err(ArchiveError::Includes(_)) => embedded_entries(dir),
        entries => entries,
    }
}

/// A `.signal` document's folder as the archive a Save writes: [`pack`]'s,
/// with the projects it links from outside embedded ([`pack_embedded`]).
pub fn pack_document(dir: &Path, id: Option<&str>) -> Result<Vec<u8>, ArchiveError> {
    in_memory(&document_entries(dir)?, id)
}

/// [`packs_to`] for a document: whether `dir` saves ([`pack_document`]) to
/// `packed`.
pub fn document_packs_to(dir: &Path, packed: &[u8]) -> Result<bool, ArchiveError> {
    holds(&document_entries(dir)?, packed)
}

/// The archive of `entries` as bytes.
fn in_memory(entries: &[(String, Content)], id: Option<&str>) -> Result<Vec<u8>, ArchiveError> {
    check_entries(entries)?;
    Ok(write_zip(entries, id, Cursor::new(Vec::new()))?.into_inner())
}

/// The archive of `entries` (name, content), in order, with the library
/// version (and project id `id`, when valid) in its comment, written into
/// `out`; each file streamed from the folder, never more bytes in all than
/// [`Limits::DEFAULT`] (a file grown since its size was checked included).
fn write_zip<W: Write + io::Seek>(
    entries: &[(String, Content)],
    id: Option<&str>,
    out: W,
) -> Result<W, ArchiveError> {
    let limits = Limits::DEFAULT;
    let options = SimpleFileOptions::DEFAULT
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(6))
        .last_modified_time(DateTime::DEFAULT)
        .unix_permissions(0o644)
        .system(System::Unix);
    let mut writer = ZipWriter::new(out);
    writer
        .set_comment(match id.filter(|id| valid_project_id(id)) {
            Some(id) => format!(
                "{LIBRARY_COMMENT}{}\n{PROJECT_COMMENT}{id}",
                crate::Library::VERSION
            ),
            None => format!("{LIBRARY_COMMENT}{}", crate::Library::VERSION),
        })
        .map_err(zip_error)?;
    let mut total = 0u64;
    for (name, content) in entries {
        writer.start_file(name, options).map_err(zip_error)?;
        let room = limits.bytes - total;
        let copied = match content {
            Content::File(path) => {
                let file = fs::File::open(path).map_err(io_error(path))?;
                io::copy(&mut file.take(room + 1), &mut writer).map_err(io_error(path))?
            }
            Content::Bytes(bytes) => {
                writer.write_all(bytes).map_err(io_error(Path::new(name)))?;
                bytes.len() as u64
            }
        };
        if copied > room {
            return Err(ArchiveError::TooLarge { max: limits.bytes });
        }
        total += copied;
    }
    writer.finish().map_err(zip_error)
}

/// Whether the project folder `dir` packs to `packed`, an archive [`pack`]
/// wrote, without packing it: the same files a project reads, each with the
/// same bytes as its entry once inflated. Nothing is compressed, so this
/// costs a read of the folder and an inflate of the archive (M2.8-12, a
/// `.signal` document's edited state). A folder that would not pack is an
/// error, as from [`pack`].
pub fn packs_to(dir: &Path, packed: &[u8]) -> Result<bool, ArchiveError> {
    let mut files = project_files(dir)?;
    let root = fs::canonicalize(dir).map_err(io_error(dir))?;
    files.extend(inside_includes(dir, &root)?);
    let entries: Vec<_> = files
        .into_iter()
        .map(|(name, path)| (name, Content::File(path)))
        .collect();
    holds(&entries, packed)
}

/// Whether the archive `packed` holds exactly `entries`.
fn holds(entries: &[(String, Content)], packed: &[u8]) -> Result<bool, ArchiveError> {
    let mut archive = ZipArchive::new(Cursor::new(packed)).map_err(zip_error)?;
    if archive.len() != entries.len() {
        return Ok(false);
    }
    // As many entries as files, each file found by its name: the same names.
    for (name, content) in entries {
        let mut entry = match archive.by_name(name) {
            Ok(entry) => entry,
            Err(zip::result::ZipError::FileNotFound) => return Ok(false),
            Err(error) => return Err(zip_error(error)),
        };
        if entry.size() != content_len(content)? {
            return Ok(false);
        }
        let same = match content {
            Content::File(path) => {
                let file = fs::File::open(path).map_err(io_error(path))?;
                same_bytes(&mut entry, file).map_err(io_error(path))?
            }
            Content::Bytes(bytes) => {
                same_bytes(&mut entry, bytes.as_slice()).map_err(io_error(Path::new(name)))?
            }
        };
        if !same {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether `a` and `b` read to the same bytes, 64 KiB at a time.
fn same_bytes(mut a: impl Read, mut b: impl Read) -> io::Result<bool> {
    const CHUNK: usize = 64 << 10;
    let (mut x, mut y) = (vec![0u8; CHUNK], vec![0u8; CHUNK]);
    loop {
        let n = fill(&mut a, &mut x)?;
        if fill(&mut b, &mut y)? != n || x[..n] != y[..n] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

/// Reads into `buf` until it is full or the reader ends; the bytes read.
fn fill(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// ADR 0035 §7: the folder a `.signal` include `file` plays from, unpacked
/// read-only under the system's temporary folder in a folder named after
/// the archive's FNV-1a 64 (`signal-include-<hash>`), so the same bytes
/// reuse one folder and a changed file unpacks into another. Left for the
/// system to clean, since any number of hosts may play it.
pub fn unpacked_include(file: &Path) -> Result<PathBuf, ArchiveError> {
    let bytes = read_archive(file)?;
    let parent = std::env::temp_dir();
    let at = parent.join(format!(
        "signal-include-{:016x}",
        signal_core::fnv1a64(&bytes)
    ));
    if unpacked_whole(&bytes, &at) {
        return Ok(at);
    }
    let fresh = unique_folder(&parent, "signal-include-new")?;
    let unpacked = unpack(&bytes, &fresh).and_then(|unpacked| {
        for name in &unpacked.files {
            let path = fresh.join(name);
            let mut permissions = fs::metadata(&path).map_err(io_error(&path))?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&path, permissions).map_err(io_error(&path))?;
        }
        Ok(())
    });
    if let Err(error) = unpacked {
        let _ = fs::remove_dir_all(&fresh);
        return Err(error);
    }
    // Another host may have unpacked the same bytes meanwhile: keep its. One
    // the system's cleaner took files from is replaced.
    if fs::rename(&fresh, &at).is_err() && !unpacked_whole(&bytes, &at) {
        let _ = fs::remove_dir_all(&at);
        if let Err(error) = fs::rename(&fresh, &at) {
            let _ = fs::remove_dir_all(&fresh);
            if !unpacked_whole(&bytes, &at) {
                return Err(io_error(&at)(error));
            }
        }
    }
    let _ = fs::remove_dir_all(&fresh);
    Ok(at)
}

/// Whether the folder `at` holds every file of the archive `bytes`, each as
/// long as its entry: the temporary folder's cleaner removes files one by
/// one, by age.
fn unpacked_whole(bytes: &[u8], at: &Path) -> bool {
    let Ok(mut archive) = ZipArchive::new(Cursor::new(bytes)) else {
        return false;
    };
    at.join(PROJECT_FILE).is_file()
        && (0..archive.len()).all(|index| {
            archive.by_index_raw(index).is_ok_and(|entry| {
                entry.is_dir()
                    || check_name(entry.name()).is_ok()
                        && fs::metadata(at.join(entry.name()))
                            .is_ok_and(|meta| meta.len() == entry.size())
            })
        })
}

/// A `.signal` file unpacked into a temporary folder for one run (`signal
/// render`, `play`, `ui`); the folder is removed when this is dropped.
#[derive(Debug)]
pub struct TempProject {
    dir: PathBuf,
}

impl TempProject {
    /// Unpacks the project file `file` under the system's temporary folder.
    pub fn unpack(file: &Path) -> Result<TempProject, ArchiveError> {
        let bytes = read_archive(file)?;
        let stem = file.file_stem().map_or_else(
            || "project".to_owned(),
            |s| s.to_string_lossy().into_owned(),
        );
        let dir = unique_folder(&std::env::temp_dir(), &format!("signal-{stem}"))?;
        let temp = TempProject { dir };
        unpack(&bytes, &temp.dir)?;
        Ok(temp)
    }

    /// The project folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}
