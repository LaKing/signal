//! What a vendoring will write, checked before anything is written.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use signal_core::LIBRARY_PREFIX;
use signal_graph::{CompositeDef, InstanceDef};
use toml_edit::{DocumentMut, Item, Value};

use super::tap::{parse, replace, rewrite, tap_composites, tap_root};
use super::{Prepared, VendorError, project_sources};
use crate::{COMPOSITES, Library, PROJECT_FILE, Project, valid_name};

/// Checks what vendoring `reference` into `dir` would write, writing nothing
/// (the checks of [`vendor`](crate::vendor::vendor): names, existing files, parsing, and that the
/// project would still load).
pub fn prepare(
    dir: &Path,
    reference: &str,
    name: Option<&str>,
    library: &Library,
) -> Result<Prepared, VendorError> {
    let not_in_library = || VendorError::NotInLibrary(reference.to_owned());
    let bare = reference
        .strip_prefix(LIBRARY_PREFIX)
        .ok_or_else(not_in_library)?;
    library.get(bare).ok_or_else(not_in_library)?;
    let top = name.unwrap_or(bare);
    if !valid_name(top) {
        return Err(VendorError::InvalidName(format!(
            "invalid composite name `{top}`; names use a-z, 0-9, _ and start with a-z"
        )));
    }

    // The composite and its dependencies, and each one's new name.
    let user = CompositeDef {
        instances: vec![InstanceDef {
            name: top.to_owned(),
            module: reference.to_owned(),
            parameters: BTreeMap::new(),
            scope: None,
        }],
        ..CompositeDef::default()
    };
    let sources = library.closure(std::iter::once(&user));
    let mut renamed = BTreeMap::new();
    for source in &sources {
        let lib_name = crate::library::library_stem(&source.path).unwrap_or(&source.path);
        let new = if lib_name == bare { top } else { lib_name };
        renamed.insert(format!("{LIBRARY_PREFIX}{lib_name}"), new.to_owned());
    }
    if let Some((dependency, _)) = renamed
        .iter()
        .find(|(old, new)| *new == top && old.as_str() != reference)
    {
        return Err(VendorError::InvalidName(format!(
            "`{top}` is the name `{dependency}` is vendored under; give another name with --as"
        )));
    }

    // Every copy, checked before anything is written. A dependency whose
    // file exists with exactly the copy's text (vendored before) is kept;
    // any other existing file refuses the whole operation.
    let mut copies = Vec::new();
    let mut reused = Vec::new();
    for source in &sources {
        let old = crate::library::library_stem(&source.path)
            .map(|n| format!("{LIBRARY_PREFIX}{n}"))
            .unwrap_or_default();
        let new = &renamed[&old];
        let path = format!("{COMPOSITES}/{new}.toml");
        let mut document = parse(&source.path, &source.text)?;
        if let Some(section) = document
            .get_mut("composite")
            .and_then(Item::as_table_like_mut)
            && let Some(item) = section.get_mut("name")
        {
            replace(item, new);
        }
        rewrite(&mut document, &renamed);
        let text = document.to_string();
        let full = dir.join(&path);
        if full.exists() {
            let same = crate::read_regular(&full).is_ok_and(|bytes| bytes == text.as_bytes());
            if old != reference && same {
                reused.push(path);
                continue;
            }
            return Err(VendorError::Exists(path));
        }
        copies.push((path, text));
    }

    // The project's own references, rewritten.
    let files = project_sources(dir)?;
    let mut edits = Vec::new();
    for file in files
        .iter()
        .filter(|f| f.path == PROJECT_FILE || f.path.starts_with(&format!("{COMPOSITES}/")))
    {
        let mut document = parse(&file.path, &file.text)?;
        if rewrite(&mut document, &renamed) {
            edits.push((file.path.clone(), document.to_string()));
        }
    }

    // The project as vendoring would leave it must load if it loaded before
    // (e.g. `--as x` beside a remaining `lib.x` reference would not: §4).
    let loaded_before = Project::from_sources_in_with(files.clone(), library, dir).is_ok();
    let prepared = Prepared {
        copies,
        edits,
        reused,
        files,
        loaded_before,
        samples: Vec::new(),
    };
    if loaded_before
        && let Err(diagnostics) = Project::from_sources_in_with(prepared.after(), library, dir)
    {
        return Err(VendorError::Invalid(diagnostics));
    }
    Ok(prepared)
}

/// ADR 0037 phase 4, ADR 0051 §10 (import): slot `slot` of the project in
/// `dir`, which links a project (`load = "<path>"`), made to hold its own
/// copy of it: the linked project's `project.toml` becomes the slot's own
/// inside (`composites/<slot>_inside.toml`, `inside_of = "<slot>"`, its
/// instances, connections and exports), its composites and patterns are
/// copied into the host (one with a name the host has with another text
/// is copied as `<slot>_<name>`, and the references to it rewritten), its
/// `ui/main.html` becomes the slot's part (`ui/parts/<slot>.html`), each
/// binding on a port an export reaches rebound to the export (`.name`),
/// and the slot loads the copy with the project's seed scope as its
/// `seed`, so it plays what the link played, bit for bit.
pub fn prepare_slot(dir: &Path, slot: &str, library: &Library) -> Result<Prepared, VendorError> {
    let files = project_sources(dir)?;
    let host_text = files
        .iter()
        .find(|f| f.path == PROJECT_FILE)
        .map(|f| f.text.clone())
        .unwrap_or_default();
    let mut host = parse(PROJECT_FILE, &host_text)?;
    let invalid = |m: String| VendorError::InvalidName(m);
    let entry = host
        .get("instances")
        .and_then(|i| i.get(slot))
        .and_then(Item::as_value)
        .and_then(Value::as_inline_table)
        .ok_or_else(|| invalid(format!("no slot `{slot}` written inline at the top level")))?;
    if entry.get("slot").is_none() {
        return Err(invalid(format!("`{slot}` is not a slot")));
    }
    if entry.get("map").is_some() {
        return Err(invalid(format!(
            "`{slot}` has a `map`: copy it after removing the map"
        )));
    }
    let load = entry
        .get("load")
        .and_then(Value::as_str)
        .filter(|l| crate::is_project_path(l))
        .ok_or_else(|| invalid(format!("`{slot}` links no project (`load = \"<path>\"`)")))?
        .to_owned();
    let source_dir = dir.join(&load);
    let source = tap_composites(project_sources(&source_dir)?)?;
    let text = |path: &str| {
        source
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.text.clone())
    };
    let source_project = parse(
        &format!("{load}/{PROJECT_FILE}"),
        &text(PROJECT_FILE).unwrap_or_default(),
    )?;
    let seed = match entry.get("seed").and_then(Value::as_integer) {
        Some(seed) => seed,
        None => source_project
            .get("project")
            .and_then(|p| p.get("seed"))
            .and_then(Item::as_integer)
            .unwrap_or(0),
    };
    let have = |path: &str| {
        files
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.text.clone())
    };
    let taken = |path: &str| have(path).is_some() || dir.join(path).exists();

    // The names: a composite or pattern the host has with another text is
    // copied under `<slot>_<name>`.
    let mut renamed: BTreeMap<String, String> = BTreeMap::new();
    let mut patterns: BTreeMap<String, String> = BTreeMap::new();
    let mut copies: Vec<(String, String)> = Vec::new();
    let mut reused: Vec<String> = Vec::new();
    for file in &source {
        for (prefix, names) in [(COMPOSITES, &mut renamed), ("patterns", &mut patterns)] {
            let Some(name) = file
                .path
                .strip_prefix(&format!("{prefix}/"))
                .and_then(|n| n.strip_suffix(".toml"))
            else {
                continue;
            };
            let path = format!("{prefix}/{name}.toml");
            let new = match have(&path) {
                Some(existing) if existing == file.text => {
                    reused.push(path);
                    name.to_owned()
                }
                Some(_) => format!("{slot}_{name}"),
                None => name.to_owned(),
            };
            names.insert(name.to_owned(), new);
        }
    }
    let texts: BTreeMap<String, String> = source
        .iter()
        .filter_map(|f| {
            let name = f
                .path
                .strip_prefix(&format!("{COMPOSITES}/"))?
                .strip_suffix(".toml")?;
            Some((name.to_owned(), f.text.clone()))
        })
        .collect();
    settle_reuse(&mut renamed, &patterns, &texts, &mut reused, &|name| {
        format!("{slot}_{name}")
    });
    let inside = crate::inside::default_name("", slot, &|n| {
        taken(&format!("{COMPOSITES}/{n}.toml")) || renamed.values().any(|v| v == n)
    });
    let retarget = |document: &mut DocumentMut| {
        rewrite(document, &renamed);
        if let Some(instances) = document
            .get_mut("instances")
            .and_then(Item::as_table_like_mut)
        {
            for (_, entry) in instances.iter_mut() {
                if let Some(pattern) = entry.as_table_like_mut().and_then(|e| e.get_mut("pattern"))
                    && let Some(new) = pattern.as_str().and_then(|p| patterns.get(p)).cloned()
                {
                    replace(pattern, &new);
                }
            }
        }
    };
    for file in &source {
        for (prefix, names) in [(COMPOSITES, &renamed), ("patterns", &patterns)] {
            let Some(name) = file
                .path
                .strip_prefix(&format!("{prefix}/"))
                .and_then(|n| n.strip_suffix(".toml"))
            else {
                continue;
            };
            let new = names.get(name).cloned().unwrap_or_else(|| name.to_owned());
            let path = format!("{prefix}/{new}.toml");
            if reused.contains(&path) {
                continue;
            }
            let mut document = parse(&file.path, &file.text)?;
            if prefix == COMPOSITES {
                if let Some(item) = document
                    .get_mut("composite")
                    .and_then(Item::as_table_like_mut)
                    .and_then(|c| c.get_mut("name"))
                {
                    replace(item, &new);
                }
                retarget(&mut document);
            }
            if taken(&path) {
                return Err(VendorError::Exists(path));
            }
            copies.push((path, document.to_string()));
        }
    }

    // The inside: the linked project's text as a composite, its sinks as
    // the taps they planned as while it was linked (the audit of
    // 2026-11-15: left sinks, the host would have two main outputs).
    let mut document = source_project.clone();
    document.remove("schema_version");
    document.remove("project");
    retarget(&mut document);
    let exports = tap_root(&mut document, &format!("`{slot}`'s project"))?;
    let inside_text = format!(
        "schema_version = 1\n\n[composite]\nname = {}\ninside_of = {}\n\n{}{exports}",
        Value::from(inside.as_str()),
        Value::from(slot),
        document.to_string().trim_start()
    );
    copies.push((format!("{COMPOSITES}/{inside}.toml"), inside_text));

    // The part: its panel, rebound on the exports.
    // A part the slot has already is kept.
    let part = format!("ui/parts/{slot}.html");
    if let Ok(panel) = crate::read_regular_to_string(source_dir.join("ui/main.html"))
        && !dir.join(&part).exists()
    {
        copies.push((part, part_of(&panel, slot, &source_project)));
    }

    // The slot loads the copy, with the seed scope it had.
    let table = host
        .get_mut("instances")
        .and_then(|i| i.get_mut(slot))
        .and_then(Item::as_value_mut)
        .and_then(Value::as_inline_table_mut)
        .ok_or_else(|| invalid(format!("no slot `{slot}`")))?;
    table.insert("load", Value::from(inside.as_str()));
    table.insert("seed", Value::from(seed));
    let edits = vec![(PROJECT_FILE.to_owned(), host.to_string())];
    let loaded_before = Project::from_sources_in_with(files.clone(), library, dir).is_ok();
    let mut prepared = Prepared {
        copies,
        edits,
        reused,
        files,
        loaded_before,
        samples: Vec::new(),
    };
    prepared.carry_samples(dir, &source_dir, slot)?;
    if let Err(diagnostics) = prepared.check(dir, library) {
        return Err(VendorError::Invalid(diagnostics));
    }
    Ok(prepared)
}

/// The local composites (`module`, a slot's module `load`) and patterns a
/// definition's text refers to.
fn local_refs(text: &str) -> (Vec<String>, Vec<String>) {
    let mut modules = Vec::new();
    let mut patterns = Vec::new();
    let Ok(table) = text.parse::<toml::Table>() else {
        return (modules, patterns);
    };
    if let Some(instances) = table.get("instances").and_then(toml::Value::as_table) {
        for entry in instances.values() {
            if let Some(module) = entry.get("module").and_then(toml::Value::as_str) {
                modules.push(module.to_owned());
            }
            if entry.get("slot").is_some()
                && let Some(load) = entry.get("load").and_then(toml::Value::as_str)
                && !crate::is_project_path(load)
            {
                modules.push(load.to_owned());
            }
            if let Some(pattern) = entry.get("pattern").and_then(toml::Value::as_str) {
                patterns.push(pattern.to_owned());
            }
        }
    }
    (modules, patterns)
}

/// Settles which incoming composites the host's identical files may stand
/// for (the audit of 2026-11-14): `composites` and `patterns` map each
/// incoming name to the name it gets (its own when the host has the same
/// text, which `reused` lists by path, or none); `texts` are the incoming
/// composites by name. A reused composite one of whose local references
/// (`module`, a slot's `load`, `pattern`) gets another name would resolve
/// the host's file of that name, not its own: it is copied too, under
/// `fresh(name)`, and so on until nothing changes. The host's files are
/// never rewritten.
pub fn settle_reuse(
    composites: &mut BTreeMap<String, String>,
    patterns: &BTreeMap<String, String>,
    texts: &BTreeMap<String, String>,
    reused: &mut Vec<String>,
    fresh: &dyn Fn(&str) -> String,
) {
    loop {
        let mut changed = false;
        for (name, text) in texts {
            let path = format!("{COMPOSITES}/{name}.toml");
            if !reused.contains(&path) {
                continue;
            }
            let (modules, pats) = local_refs(text);
            let moved = modules
                .iter()
                .any(|m| composites.get(m).is_some_and(|n| n != m))
                || pats.iter().any(|p| patterns.get(p).is_some_and(|n| n != p));
            if moved {
                reused.retain(|r| *r != path);
                composites.insert(name.clone(), fresh(name));
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// ADR 0035 §11: the top-level include `key` of the project in `dir`
/// (`key = { project = "<path>" }`) turned into the host's own text, as
/// `name` (default `key`): the included `project.toml` becomes
/// `composites/<name>.toml` with `[composite] seed` its seed scope (so the
/// copy draws the streams the include drew), its sinks their taps
/// (`std.audio_tap`, its channels exported as the include's were), its
/// composites and patterns copied (one with a name the host has with
/// another text as `<name>_<x>`, references rewritten), its `set` folded
/// into the copied entries, and the entry `module = "<name>"` with its
/// exported values. The host renders bit-identically. Its panel is not
/// copied (the host's panel shows an include's; a composite's has none).
pub fn prepare_include(
    dir: &Path,
    key: &str,
    name: Option<&str>,
    library: &Library,
) -> Result<Prepared, VendorError> {
    let files = project_sources(dir)?;
    let host_text = files
        .iter()
        .find(|f| f.path == PROJECT_FILE)
        .map(|f| f.text.clone())
        .unwrap_or_default();
    let mut host = parse(PROJECT_FILE, &host_text)?;
    let invalid = |m: String| VendorError::InvalidName(m);
    let top = name.unwrap_or(key).to_owned();
    if !valid_name(&top) {
        return Err(invalid(format!(
            "invalid composite name `{top}`; names use a-z, 0-9, _ and start with a-z"
        )));
    }
    let entry = host
        .get("instances")
        .and_then(|i| i.get(key))
        .and_then(Item::as_value)
        .and_then(Value::as_inline_table)
        .ok_or_else(|| {
            invalid(format!(
                "no include `{key}` written inline at the top level"
            ))
        })?
        .clone();
    let path = entry
        .get("project")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            invalid(format!(
                "`{key}` includes no project (`project = \"<path>\"`)"
            ))
        })?
        .to_owned();
    let source_dir = crate::include_folder(dir, &path)
        .ok_or_else(|| invalid(format!("`{key}`: `{path}` does not unpack")))?;
    let source = tap_composites(project_sources(&source_dir)?)?;
    let text = |path: &str| {
        source
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.text.clone())
    };
    let source_project = parse(
        &format!("{path}/{PROJECT_FILE}"),
        &text(PROJECT_FILE).unwrap_or_default(),
    )?;
    let seed = match entry.get("seed").and_then(Value::as_integer) {
        Some(seed) => seed,
        None => source_project
            .get("project")
            .and_then(|p| p.get("seed"))
            .and_then(Item::as_integer)
            .unwrap_or(0),
    };
    let have = |path: &str| {
        files
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.text.clone())
    };
    let taken = |path: &str| have(path).is_some() || dir.join(path).exists();
    let mut renamed: BTreeMap<String, String> = BTreeMap::new();
    let mut patterns: BTreeMap<String, String> = BTreeMap::new();
    let mut copies: Vec<(String, String)> = Vec::new();
    let mut reused: Vec<String> = Vec::new();
    for file in &source {
        for (prefix, names) in [(COMPOSITES, &mut renamed), ("patterns", &mut patterns)] {
            let Some(stem) = file
                .path
                .strip_prefix(&format!("{prefix}/"))
                .and_then(|n| n.strip_suffix(".toml"))
            else {
                continue;
            };
            let at = format!("{prefix}/{stem}.toml");
            let new = match have(&at) {
                Some(existing) if existing == file.text => {
                    reused.push(at);
                    stem.to_owned()
                }
                Some(_) => format!("{top}_{stem}"),
                None => stem.to_owned(),
            };
            names.insert(stem.to_owned(), new);
        }
    }
    let texts: BTreeMap<String, String> = source
        .iter()
        .filter_map(|f| {
            let name = f
                .path
                .strip_prefix(&format!("{COMPOSITES}/"))?
                .strip_suffix(".toml")?;
            Some((name.to_owned(), f.text.clone()))
        })
        .collect();
    settle_reuse(&mut renamed, &patterns, &texts, &mut reused, &|stem| {
        format!("{top}_{stem}")
    });
    let composite_path = format!("{COMPOSITES}/{top}.toml");
    if taken(&composite_path) || renamed.values().any(|v| *v == top) {
        return Err(VendorError::Exists(composite_path));
    }
    let retarget = |document: &mut DocumentMut| {
        rewrite(document, &renamed);
        if let Some(instances) = document
            .get_mut("instances")
            .and_then(Item::as_table_like_mut)
        {
            for (_, entry) in instances.iter_mut() {
                if let Some(pattern) = entry.as_table_like_mut().and_then(|e| e.get_mut("pattern"))
                    && let Some(new) = pattern.as_str().and_then(|p| patterns.get(p)).cloned()
                {
                    replace(pattern, &new);
                }
            }
        }
    };
    for file in &source {
        for (prefix, names) in [(COMPOSITES, &renamed), ("patterns", &patterns)] {
            let Some(stem) = file
                .path
                .strip_prefix(&format!("{prefix}/"))
                .and_then(|n| n.strip_suffix(".toml"))
            else {
                continue;
            };
            let new = names.get(stem).cloned().unwrap_or_else(|| stem.to_owned());
            let at = format!("{prefix}/{new}.toml");
            if reused.contains(&at) {
                continue;
            }
            let mut document = parse(&file.path, &file.text)?;
            if prefix == COMPOSITES {
                if let Some(item) = document
                    .get_mut("composite")
                    .and_then(Item::as_table_like_mut)
                    .and_then(|c| c.get_mut("name"))
                {
                    replace(item, &new);
                }
                retarget(&mut document);
            }
            if taken(&at) {
                return Err(VendorError::Exists(at));
            }
            copies.push((at, document.to_string()));
        }
    }

    // The root as a composite: sinks as their taps, `set` folded in.
    let mut document = source_project.clone();
    document.remove("schema_version");
    document.remove("project");
    retarget(&mut document);
    if let Some(set) = entry.get("set").and_then(Value::as_inline_table) {
        for (target, value) in set.iter() {
            let Some((instance, parameter)) = target.split_once('.') else {
                continue;
            };
            let Some(x) = value
                .as_float()
                .or_else(|| value.as_integer().map(|i| i as f64))
            else {
                continue;
            };
            if let Some(table) = document
                .get_mut("instances")
                .and_then(|i| i.get_mut(instance))
                .and_then(Item::as_value_mut)
                .and_then(Value::as_inline_table_mut)
            {
                table.insert(parameter, crate::write::number(x));
            } else {
                return Err(invalid(format!(
                    "`{key}`'s set names `{target}`, not an inline entry of its project: fold it by hand"
                )));
            }
        }
    }
    let exports = tap_root(&mut document, &format!("`{key}`'s project"))?;
    let composite_text = format!(
        "schema_version = 1\n\n# Copied from the include `{key}` (`{path}`) by `signal vendor --include` (ADR 0035 §11).\n[composite]\nname = {}\nseed = {seed}\n\n{}{exports}",
        Value::from(top.as_str()),
        document.to_string().trim_start()
    );
    copies.push((composite_path, composite_text));

    // The entry: the composite, with the values set on it.
    let table = host
        .get_mut("instances")
        .and_then(|i| i.get_mut(key))
        .and_then(Item::as_value_mut)
        .and_then(Value::as_inline_table_mut)
        .ok_or_else(|| invalid(format!("no include `{key}`")))?;
    for reserved in ["project", "seed", "set"] {
        table.remove(reserved);
    }
    let mut rebuilt = toml_edit::InlineTable::new();
    rebuilt.insert("module", Value::from(top.as_str()));
    for (k, v) in table.iter() {
        rebuilt.insert(k, v.clone());
    }
    rebuilt.fmt();
    *table = rebuilt;
    let edits = vec![(PROJECT_FILE.to_owned(), host.to_string())];
    let loaded_before = Project::from_sources_in_with(files.clone(), library, dir).is_ok();
    let mut prepared = Prepared {
        copies,
        edits,
        reused,
        files,
        loaded_before,
        samples: Vec::new(),
    };
    prepared.carry_samples(dir, &source_dir, &top)?;
    if let Err(diagnostics) = prepared.check(dir, library) {
        return Err(VendorError::Invalid(diagnostics));
    }
    Ok(prepared)
}

/// A project's panel as the part of slot `slot` holding it: the marker
/// written, each binding on a port an export of `project` reaches rebound
/// to that export (`.name`), the others kept (paths inside the content).
fn part_of(panel: &str, slot: &str, project: &DocumentMut) -> String {
    let mut exports: BTreeMap<String, String> = BTreeMap::new();
    if let Some(roles) = project.get("exports").and_then(Item::as_table_like) {
        for (_, role) in roles.iter() {
            let Some(role) = role.as_table_like() else {
                continue;
            };
            for (name, value) in role.iter() {
                let targets: Vec<String> = match value.as_value() {
                    Some(Value::String(s)) => vec![s.value().clone()],
                    Some(Value::Array(a)) => a
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect(),
                    _ => Vec::new(),
                };
                for target in targets {
                    exports
                        .entry(format!("/{target}"))
                        .or_insert_with(|| format!(".{name}"));
                }
            }
        }
    }
    let marked = panel.replacen(
        "<signal-panel",
        &format!("<signal-panel part=\"{slot}\""),
        1,
    );
    let mut out = String::with_capacity(marked.len());
    let mut rest = marked.as_str();
    while let Some(at) = rest.find("bind=\"") {
        let (before, after) = rest.split_at(at + "bind=\"".len());
        out.push_str(before);
        let end = after.find('"').unwrap_or(after.len());
        let rebound: Vec<String> = after[..end]
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|a| !a.is_empty())
            .map(|a| exports.get(a).cloned().unwrap_or_else(|| a.to_owned()))
            .collect();
        out.push_str(&rebound.join(" "));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// The first of `dir`'s `relative` path and its folders (below `dir`) that
/// is a symbolic link, if any.
pub(super) fn linked_on_the_way(dir: &Path, relative: &str) -> Option<PathBuf> {
    let mut at = dir.to_owned();
    for part in Path::new(relative).components() {
        at.push(part);
        if fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return Some(at);
        }
    }
    None
}
