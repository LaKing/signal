use std::fs;

use super::tap::Written;
use crate::{COMPOSITES, PROJECT_FILE};

/// audit 2026-10-23: taking back a vendoring never overwrites an edit
/// made after it wrote (a person's editor takes no lock): a rewritten
/// file edited since is left as edited, a new file edited since is kept;
/// the files still as vendoring wrote them are taken back.
#[test]
fn undo_keeps_an_edit_made_meanwhile() {
    let dir = std::env::temp_dir().join(format!("signal-vendor-undo-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join(COMPOSITES)).unwrap();
    let project = dir.join(PROJECT_FILE);
    let copy = dir.join("composites/a.toml");
    let other = dir.join("composites/b.toml");
    fs::write(&project, "rewritten").unwrap();
    fs::write(&copy, "copy").unwrap();
    fs::write(&other, "copy b").unwrap();
    let mut written = Written::new(&dir);
    written
        .replaced
        .push((project.clone(), "original".into(), "rewritten".into()));
    written.created.push((copy.clone(), "copy".into()));
    written.created.push((other.clone(), "copy b".into()));
    // Edited after vendoring wrote: gain 0.25 -> 0.5, and one copy.
    fs::write(&project, "edited: gain = 0.5").unwrap();
    fs::write(&other, "copy b, edited").unwrap();
    written.undo();
    assert_eq!(fs::read_to_string(&project).unwrap(), "edited: gain = 0.5");
    assert!(!copy.exists(), "the untouched copy is taken back");
    assert_eq!(fs::read_to_string(&other).unwrap(), "copy b, edited");

    // Not edited: the original is written back.
    let mut written = Written::new(&dir);
    fs::write(&project, "rewritten").unwrap();
    written
        .replaced
        .push((project.clone(), "original".into(), "rewritten".into()));
    written.undo();
    assert_eq!(fs::read_to_string(&project).unwrap(), "original");
    fs::remove_dir_all(&dir).unwrap();
}
