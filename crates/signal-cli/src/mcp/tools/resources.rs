//! The documents and project files a client can read.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::{bare, lock};
use crate::mcp::Context;

// ---------------------------------------------------------------------------
// Resources: the project's text files and the docs an agent needs.

const DOCS: &[(&str, &str)] = &[
    (
        "agent-interface.md",
        include_str!("../../../../../docs/agent-interface.md"),
    ),
    (
        "module-contract.md",
        include_str!("../../../../../docs/module-contract.md"),
    ),
    (
        "project-format.md",
        include_str!("../../../../../docs/project-format.md"),
    ),
    (
        "ui-protocol.md",
        include_str!("../../../../../docs/ui-protocol.md"),
    ),
];

/// Whether `path` is a link (not followed).
pub(super) fn linked(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// The project's own text files, as the read and write tools reach them:
/// `project.toml`, `composites/*.toml`, `patterns/*.toml`, `ui/*.html` and
/// `ui/schematic.toml`, by path relative to the folder, in path order. A
/// file that is a link, or in a folder that is one, is never listed (as
/// `read_file` refuses it).
fn project_text_files(dir: &Path) -> Vec<String> {
    let own_file = |path: &Path| {
        !linked(path) && fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
    };
    let mut paths = Vec::new();
    if own_file(&dir.join("project.toml")) {
        paths.push("project.toml".to_owned());
    }
    for (folder, extension) in [("composites", "toml"), ("patterns", "toml"), ("ui", "html")] {
        let full = dir.join(folder);
        if linked(&full) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&full) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|entry| {
                let path = entry.path();
                path.extension().is_some_and(|e| e == extension) && own_file(&path)
            })
            .filter_map(|entry| entry.file_name().to_str().map(|n| format!("{folder}/{n}")))
            .filter(|path| !path.split('/').any(|part| part.starts_with('.')))
            .collect();
        if folder == "ui" && own_file(&full.join("schematic.toml")) {
            names.push("ui/schematic.toml".to_owned());
        }
        paths.extend(names);
    }
    paths.sort();
    paths
}

fn mime(path: &str) -> &'static str {
    if path.ends_with(".html") {
        "text/html"
    } else {
        "application/toml"
    }
}

/// `resources/list`.
pub(crate) fn resources(context: &Context) -> Vec<Value> {
    let mut list: Vec<Value> = project_text_files(&context.dir)
        .iter()
        .map(|path| {
            json!({
                "uri": format!("signal://project/{path}"),
                "name": path,
                "mimeType": mime(path),
            })
        })
        .collect();
    list.push(json!({"uri": "signal://modules", "name": "modules", "description": "The module catalogue (as `signal modules --json`)", "mimeType": "application/json"}));
    list.extend(DOCS.iter().map(|(name, _)| {
        json!({"uri": format!("signal://docs/{name}"), "name": name, "mimeType": "text/markdown"})
    }));
    list
}

/// `resources/read`.
pub(crate) fn read_resource(context: &Context, uri: &str) -> Result<Value, String> {
    if let Some(name) = uri.strip_prefix("signal://docs/") {
        let (_, text) = DOCS
            .iter()
            .find(|(doc, _)| *doc == name)
            .ok_or_else(|| format!("Resource not found: {uri}"))?;
        return Ok(json!({"uri": uri, "mimeType": "text/markdown", "text": text}));
    }
    if uri == "signal://modules" {
        let reply = lock(context)
            .client
            .request(json!({"type": "modules"}))
            .map_err(|e| e["message"].as_str().unwrap_or("").to_owned())?;
        return Ok(
            json!({"uri": uri, "mimeType": "application/json", "text": bare(reply).to_string()}),
        );
    }
    // Only one of the project's own text files, never another path, a link
    // or a file in a linked folder.
    let path = uri
        .strip_prefix("signal://project/")
        .ok_or_else(|| format!("Resource not found: {uri}"))?;
    if !project_text_files(&context.dir).iter().any(|p| p == path) {
        return Err(format!("Resource not found: {uri}"));
    }
    let text = signal_project::read_regular_to_string(context.dir.join(path))
        .map_err(|_| format!("Resource not found: {uri}"))?;
    Ok(json!({"uri": uri, "mimeType": mime(path), "text": text}))
}
