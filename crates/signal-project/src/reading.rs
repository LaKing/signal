//! The files of a project folder, read.

use std::path::Path;
use std::{fs, io};

use super::{
    COMPOSITES, Diagnostic, INTERFACES, LoadError, PROJECT_FILE, Severity, SourceFile, pattern,
};

/// The bytes of the file at `path`, read only when it is a regular file (a
/// link to one is followed): a FIFO, a device (a link to `/dev/zero`), a
/// socket or a folder is refused with [`io::ErrorKind::InvalidInput`]
/// before it is opened, and opened without blocking should one be swapped
/// in meanwhile (then refused once open), so a project's file can neither
/// block its reader nor be read without end (review 2026-11-01,
/// special-file-project-toml). Every read of a project's own text files
/// (`project.toml`, its other sources and its presentation files) goes
/// through it or [`read_regular_to_string`].
pub fn read_regular(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let path = path.as_ref();
    let refused = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        )
    };
    if !fs::metadata(path)?.is_file() {
        return Err(refused());
    }
    let opened = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !opened.metadata()?.is_file() {
        return Err(refused());
    }
    let mut bytes = Vec::new();
    opened.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{} is larger than {} MiB, more than any project file",
                path.display(),
                MAX_FILE >> 20
            ),
        ));
    }
    Ok(bytes)
}

/// The largest file [`read_regular`] reads: far above any project's text
/// file (a pattern at capacity is under 2 MB), so a sparse or huge file
/// cannot take the memory.
pub const MAX_FILE: u64 = 64 << 20;

/// [`read_regular`] as UTF-8 text ([`io::ErrorKind::InvalidData`] if it is
/// not).
pub fn read_regular_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    let path = path.as_ref();
    String::from_utf8(read_regular(path)?).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not UTF-8", path.display()),
        )
    })
}

/// A project folder's files as read: `project.toml`, every
/// `composites/*.toml`, every `patterns/*.toml` and every
/// `interfaces/*.toml`, each folder in name order, without checking what
/// they say (a project that does not load can still be read and patched).
pub fn read_sources(dir: &Path) -> Result<Vec<SourceFile>, LoadError> {
    let mut paths = vec![PROJECT_FILE.to_owned()];
    for folder in [COMPOSITES, pattern::PATTERNS, INTERFACES] {
        let full = dir.join(folder);
        match fs::read_dir(&full) {
            Ok(entries) => {
                let mut names = Vec::new();
                for entry in entries {
                    let entry = entry.map_err(|error| LoadError::Io {
                        path: full.clone(),
                        error,
                    })?;
                    let path = entry.path();
                    if path.extension().is_some_and(|e| e == "toml") && path.is_file() {
                        names.push(entry.file_name().to_string_lossy().into_owned());
                    }
                }
                names.sort();
                paths.extend(names.into_iter().map(|n| format!("{folder}/{n}")));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(LoadError::Io { path: full, error }),
        }
    }

    let mut files = Vec::new();
    let mut diagnostics = Vec::new();
    for path in paths {
        let full = dir.join(&path);
        let bytes = read_regular(&full).map_err(|error| LoadError::Io { path: full, error })?;
        match String::from_utf8(bytes) {
            Ok(text) => files.push(SourceFile { path, text }),
            Err(_) => diagnostics.push(Diagnostic {
                severity: Severity::Error,
                file: path,
                line: 1,
                column: 1,
                message: "the file is not UTF-8".to_owned(),
            }),
        }
    }
    if !diagnostics.is_empty() {
        return Err(LoadError::Invalid(diagnostics));
    }
    Ok(files)
}
