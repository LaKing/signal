//! The files of a project folder an archive holds.

use std::collections::BTreeMap;
use std::fs;

use std::path::{Path, PathBuf};

use super::{ArchiveError, FINDER_ICON, io_error};
use crate::PROJECT_FILE;

/// Whether a project reads the file at `relative` (`/`-separated): its
/// `project.toml`, a composite in `composites/`, a pattern in `patterns/`,
/// an interface template in `interfaces/` (ADR 0037 §3), a file under
/// `ui/`, or its `snapshots.toml` (ADR 0041).
pub(super) fn read_by_project(relative: &str) -> bool {
    let parts: Vec<&str> = relative.split('/').collect();
    match parts.as_slice() {
        [PROJECT_FILE] | [crate::snapshot::SNAPSHOTS_FILE] => true,
        ["composites" | "patterns" | "interfaces", name] => name.ends_with(".toml"),
        ["ui", _, ..] => true,
        _ => false,
    }
}

/// The folder's files a project reads, by their `/`-separated path.
pub(super) fn project_files(dir: &Path) -> Result<BTreeMap<String, PathBuf>, ArchiveError> {
    let mut files = BTreeMap::new();
    let mut pending = vec![(dir.to_owned(), String::new())];
    while let Some((folder, prefix)) = pending.pop() {
        for entry in fs::read_dir(&folder).map_err(io_error(&folder))? {
            let entry = entry.map_err(io_error(&folder))?;
            let path = entry.path();
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                return Err(ArchiveError::NotUtf8(path));
            };
            // Hidden files and folders (.DS_Store, .git) are never read.
            if name.starts_with('.') || name == FINDER_ICON {
                continue;
            }
            let relative = format!("{prefix}{name}");
            let kind = entry.file_type().map_err(io_error(&path))?;
            if kind.is_symlink()
                && prefix.is_empty()
                && (name == "composites"
                    || name == "patterns"
                    || name == "interfaces"
                    || name == "ui")
            {
                return Err(ArchiveError::Symlink(relative));
            }
            if kind.is_dir() {
                // Only composites/, patterns/, interfaces/ and ui/ hold files
                // a project reads.
                let top = relative.split('/').next().unwrap_or_default();
                let flat = matches!(top, "composites" | "patterns" | "interfaces");
                if flat && prefix.is_empty() || top == "ui" {
                    pending.push((path, format!("{relative}/")));
                }
            } else if read_by_project(&relative) {
                if kind.is_symlink() {
                    return Err(ArchiveError::Symlink(relative));
                }
                if kind.is_file() {
                    files.insert(relative, path);
                }
            }
        }
    }
    if !files.contains_key(PROJECT_FILE) {
        return Err(ArchiveError::NoProjectFile);
    }
    // ADR 0038 §3: a capture slot's render file is a project file wherever
    // in the folder it lies; one missing is left out (the render says so).
    let mut extra: Vec<String> = fs::read_to_string(dir.join(PROJECT_FILE))
        .map(|text| crate::render_paths(&text))
        .unwrap_or_default();
    // ADR 0056 §1: a sample pattern's WAV is a project file too.
    for (relative, path) in &files {
        if relative.starts_with("patterns/")
            && relative.ends_with(".toml")
            && let Ok(text) = crate::read_regular_to_string(path)
            && let Some(file) = crate::sample_file(&text)
            && !extra.contains(&file)
        {
            extra.push(file);
        }
    }
    {
        for relative in extra {
            // Every component, folders included, as the walk above judges
            // them: a link anywhere on the way is refused, so no file
            // outside the folder is read.
            let mut path = dir.to_owned();
            let mut regular = true;
            for part in relative.split('/') {
                path.push(part);
                match fs::symlink_metadata(&path) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(ArchiveError::Symlink(relative));
                    }
                    Ok(_) => {}
                    Err(_) => {
                        regular = false;
                        break;
                    }
                }
            }
            if regular && fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                files.insert(relative, path);
            }
        }
    }
    Ok(files)
}

/// ADR 0035 §13: the files of the projects `dir`'s project includes (or
/// loads into slots) from inside its own folder, and theirs in turn, by
/// their names in the archive (their paths relative to `root`).
pub(super) fn inside_includes(
    dir: &Path,
    root: &Path,
) -> Result<BTreeMap<String, PathBuf>, ArchiveError> {
    let mut found = BTreeMap::new();
    let mut todo = vec![dir.to_owned()];
    let mut seen: Vec<PathBuf> = Vec::new();
    while let Some(folder) = todo.pop() {
        let Ok(sources) = crate::read_sources(&folder) else {
            continue;
        };
        for written in crate::include::included_paths(&sources) {
            let Ok(canonical) = fs::canonicalize(folder.join(&written)) else {
                continue;
            };
            if !canonical.starts_with(root) || canonical == root || seen.contains(&canonical) {
                continue;
            }
            seen.push(canonical.clone());
            let Ok(relative) = canonical.strip_prefix(root) else {
                continue;
            };
            let prefix = relative.to_string_lossy().replace('\\', "/");
            if canonical.is_file() {
                // A `.signal` include inside the folder: the file itself.
                found.insert(prefix, canonical);
                continue;
            }
            for (name, path) in project_files(&canonical)? {
                found.insert(format!("{prefix}/{name}"), path);
            }
            todo.push(canonical);
        }
    }
    Ok(found)
}

/// `dir` and the folders of the projects it includes (or loads into slots)
/// from inside `root`, and theirs in turn: each folder whose own includes a
/// pack must hold.
fn inside_folders(dir: &Path, root: &Path) -> Vec<PathBuf> {
    let mut folders = vec![dir.to_owned()];
    let mut todo = vec![dir.to_owned()];
    while let Some(folder) = todo.pop() {
        let Ok(sources) = crate::read_sources(&folder) else {
            continue;
        };
        for written in crate::include::included_paths(&sources) {
            let Ok(canonical) = fs::canonicalize(folder.join(&written)) else {
                continue;
            };
            if canonical.is_dir()
                && canonical.starts_with(root)
                && !folders.contains(&canonical)
                && canonical != *root
            {
                folders.push(canonical.clone());
                todo.push(canonical);
            }
        }
    }
    folders
}

/// The includes of `dir`'s project and of its inside includes (the audit of
/// 2026-11-14: a child's own includes too) that lie outside `root`: their
/// paths as written, the folder naming one other than `dir` shown after it.
pub(super) fn outside_includes(dir: &Path, root: &Path) -> Vec<String> {
    let mut outside = Vec::new();
    for folder in inside_folders(dir, root) {
        let Ok(sources) = crate::read_sources(&folder) else {
            continue;
        };
        for written in crate::include::included_paths(&sources) {
            // An absolute path reads the original even from an unpacked copy
            // (the review of 4d37bf8): --embed writes it relative.
            let absolute = Path::new(&written).is_absolute();
            let inside = fs::canonicalize(folder.join(&written)).is_ok_and(|f| f.starts_with(root));
            if absolute && inside {
                outside.push(format!("{written} (an absolute path)"));
            } else if !inside {
                let canonical_dir = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_owned());
                outside.push(match folder.strip_prefix(&canonical_dir) {
                    Ok(rel) if !rel.as_os_str().is_empty() => {
                        format!("{written} (in {})", rel.display())
                    }
                    _ => written,
                });
            }
        }
    }
    outside
}

/// The files [`pack`](crate::archive::pack) would take from `dir`, by their paths: what a
/// project reads, never hidden files, `.git` or anything else in the
/// folder.
pub fn project_file_paths(dir: &Path) -> Result<Vec<PathBuf>, ArchiveError> {
    let mut files = project_files(dir)?;
    let root = fs::canonicalize(dir).map_err(io_error(dir))?;
    files.extend(inside_includes(dir, &root)?);
    Ok(files.into_values().collect())
}
