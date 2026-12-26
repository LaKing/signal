//! What a project includes from outside its folder, embedded.

use std::collections::BTreeMap;
use std::fs;

use std::path::{Path, PathBuf};

use super::folder::project_files;
use super::{ArchiveError, Content, in_memory, io_error, unpacked_include};
use crate::PROJECT_FILE;

/// ADR 0035 §13: the project folder `dir` as a `.signal` archive with every
/// project it includes (or loads into a slot) from outside the folder
/// **embedded**, under `includes/<key>/` (`<key>` the including instance,
/// `<composite>_<instance>` in a composite's file, numbered when taken).
/// Every project in the archive is walked, the included ones too (the
/// review of 4d37bf8: a child's own outside include was left out), and
/// each `project` (or `load`) value naming one is rewritten (only those
/// values, with `toml_edit`) to its path in the archive, relative, so the
/// archive renders as the folder does and never reads the folder it came
/// from (an absolute path to a project inside is rewritten too). One
/// folder included twice is embedded once. An include inside the folder is
/// packed at its path (a `.signal` one as its file); a `.signal` file from
/// outside is embedded unpacked. One that is not there is refused
/// ([`ArchiveError::Missing`]), whichever project names it.
pub fn pack_embedded(dir: &Path, id: Option<&str>) -> Result<Vec<u8>, ArchiveError> {
    in_memory(&embedded_entries(dir)?, id)
}

/// `rest` under the archive folder `at` (`""`: the root).
fn under(at: &str, rest: &str) -> String {
    if at.is_empty() {
        rest.to_owned()
    } else {
        format!("{at}/{rest}")
    }
}

/// The path from the archive folder `from` to `to`, `/`-separated.
pub(super) fn relative(from: &str, to: &str) -> String {
    let from: Vec<&str> = from.split('/').filter(|p| !p.is_empty()).collect();
    let to: Vec<&str> = to.split('/').filter(|p| !p.is_empty()).collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts = vec![".."; from.len() - common];
    parts.extend(&to[common..]);
    if parts.is_empty() {
        ".".to_owned()
    } else {
        parts.join("/")
    }
}

/// `written` as [`relative`] would spell it: no `./`, no trailing `/`.
fn spelled(written: &str) -> &str {
    let mut text = written.trim_end_matches('/');
    while let Some(rest) = text.strip_prefix("./") {
        text = rest;
    }
    text
}

/// [`pack_embedded`]'s entries.
pub(super) fn embedded_entries(dir: &Path) -> Result<Vec<(String, Content)>, ArchiveError> {
    let root = fs::canonicalize(dir).map_err(io_error(dir))?;
    // Each project (or `.signal` file) the archive holds, by its canonical
    // path, at its folder in the archive (`""`: the root).
    let mut placed: BTreeMap<PathBuf, String> = BTreeMap::from([(root.clone(), String::new())]);
    let mut todo = vec![(root.clone(), String::new())];
    let mut entries: BTreeMap<String, Content> = BTreeMap::new();
    let mut refused: Vec<String> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    while let Some((folder, at)) = todo.pop() {
        let files = project_files(&folder)?;
        for (name, path) in &files {
            entries.insert(under(&at, name), Content::File(path.clone()));
        }
        for (name, path) in &files {
            let definition = name == PROJECT_FILE
                || (name.starts_with("composites/") && name.ends_with(".toml"));
            if !definition {
                continue;
            }
            let Ok(text) = crate::read_regular_to_string(path) else {
                continue;
            };
            let Ok(mut document) = text.parse::<toml_edit::DocumentMut>() else {
                continue;
            };
            let prefix = name
                .strip_prefix("composites/")
                .and_then(|n| n.strip_suffix(".toml"))
                .map(|c| format!("{c}_"))
                .unwrap_or_default();
            let mut changed = false;
            let Some(instances) = document
                .get_mut("instances")
                .and_then(toml_edit::Item::as_table_like_mut)
            else {
                continue;
            };
            for (instance, entry) in instances.iter_mut() {
                let Some(entry) = entry.as_table_like_mut() else {
                    continue;
                };
                let key = if entry.get("project").is_some() {
                    "project"
                } else if entry.get("slot").is_some() && entry.get("load").is_some() {
                    "load"
                } else {
                    continue;
                };
                let Some(written) = entry.get(key).and_then(|v| v.as_str()).map(str::to_owned)
                else {
                    continue;
                };
                if !crate::is_project_path(&written) && key == "load" {
                    continue;
                }
                // One that is not there cannot be embedded: named, not left
                // out, in the embedded projects too (an archive without it
                // would not open).
                let Ok(found) = fs::canonicalize(folder.join(&written)) else {
                    missing.push(if folder == root {
                        written
                    } else {
                        format!("{written} (in {})", folder.display())
                    });
                    continue;
                };
                let place = if let Some(place) = placed.get(&found) {
                    place.clone()
                } else if let Ok(place) = found
                    .strip_prefix(&root)
                    .map(|rest| under("", &rest.to_string_lossy()))
                    .or_else(|_| {
                        found
                            .strip_prefix(&folder)
                            .map(|rest| under(&at, &rest.to_string_lossy()))
                    })
                {
                    // Inside the folder (or inside the embedded project
                    // naming it): at its own path.
                    placed.insert(found.clone(), place.clone());
                    if found.is_file() {
                        entries.insert(place.clone(), Content::File(found.clone()));
                    } else {
                        todo.push((found.clone(), place.clone()));
                    }
                    place
                } else {
                    // ADR 0035 §13: a `.signal` include is embedded unpacked.
                    let found = if found.is_file() {
                        match unpacked_include(&found)
                            .and_then(|f| fs::canonicalize(&f).map_err(io_error(&f)))
                        {
                            Ok(unpacked) => unpacked,
                            Err(why) => {
                                refused.push(format!("{written} ({why})"));
                                continue;
                            }
                        }
                    } else {
                        found
                    };
                    match placed.get(&found) {
                        Some(place) => place.clone(),
                        None => {
                            let base = format!("includes/{prefix}{}", instance.get());
                            let mut place = base.clone();
                            let mut n = 2;
                            let taken = |place: &str| {
                                placed.values().any(|v| v == place)
                                    || entries.keys().any(|e| e.starts_with(&format!("{place}/")))
                                    || root.join(place).exists()
                            };
                            while taken(&place) {
                                place = format!("{base}_{n}");
                                n += 1;
                            }
                            placed.insert(found.clone(), place.clone());
                            todo.push((found, place.clone()));
                            place
                        }
                    }
                };
                let wanted = relative(&at, &place);
                if spelled(&written) == wanted {
                    continue;
                }
                if let Some(value) = entry.get_mut(key).and_then(toml_edit::Item::as_value_mut) {
                    let decor = value.decor().clone();
                    *value = toml_edit::Value::from(wanted.as_str());
                    *value.decor_mut() = decor;
                    changed = true;
                }
            }
            if changed {
                entries.insert(
                    under(&at, name),
                    Content::Bytes(document.to_string().into_bytes()),
                );
            }
        }
    }
    if !missing.is_empty() {
        return Err(ArchiveError::Missing(missing));
    }
    if !refused.is_empty() {
        return Err(ArchiveError::Includes(refused));
    }
    Ok(entries.into_iter().collect())
}
