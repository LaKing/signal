//! AGENTS.md "File length": no source file is longer than [`LIMIT`] lines,
//! so that each can be read whole. The exceptions are named here, each with
//! its reason and a bound of its own; one that shrank under the limit is an
//! exception no more.

use std::fs;
use std::path::{Path, PathBuf};

const LIMIT: usize = 1000;

/// Relative path, the most lines it may have, and why it is one file.
const EXCEPTIONS: [(&str, usize, &str); 2] = [
    (
        "crates/signal-engine/src/shared.rs",
        1800,
        "one audited module (AGENTS.md rule 9, ADR 0020), read as a whole",
    ),
    (
        "crates/signal-ui/src/entities.rs",
        2300,
        "a table of the HTML character names, no logic",
    ),
];

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "target") {
                sources(&path, found);
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ["rs", "js", "mjs", "css", "html", "wgsl", "sh"].contains(&e))
        {
            found.push(path);
        }
    }
}

#[test]
fn no_source_file_is_over_a_thousand_lines() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["crates", "lab", "ui", "scripts", "projects"] {
        sources(&root.join(dir), &mut files);
    }
    files.extend(["install.sh", "start.sh"].map(|f| root.join(f)));
    assert!(files.len() > 700, "the walk found {} files", files.len());
    let mut long = Vec::new();
    let mut seen = 0;
    for file in &files {
        let path = file.strip_prefix(&root).unwrap().to_string_lossy();
        let lines = fs::read_to_string(file).unwrap().lines().count();
        match EXCEPTIONS.iter().find(|(name, ..)| *name == path) {
            Some((_, most, why)) => {
                seen += 1;
                assert!(lines > LIMIT, "{path} needs no exception: {lines} lines");
                if lines > *most {
                    long.push(format!("{path}: {lines} lines, over its {most} ({why})"));
                }
            }
            None if lines > LIMIT => long.push(format!("{path}: {lines} lines")),
            None => {}
        }
    }
    assert_eq!(seen, EXCEPTIONS.len(), "every exception is a file");
    assert!(
        long.is_empty(),
        "split these by what they do (AGENTS.md):\n{long:#?}"
    );
}
