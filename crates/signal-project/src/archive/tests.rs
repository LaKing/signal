use std::path::Path;

use super::folder::read_by_project;
use super::unpack::{check_name, comment_project_id, library_version, project_id};
use super::{ArchiveError, pack, pack_identified, packs_to};

#[test]
fn names_are_relative_paths_inside_the_project() {
    for good in ["project.toml", "ui/assets/knob.svg", "ui/"] {
        assert!(check_name(good).is_ok(), "{good}");
    }
    for bad in [
        "",
        "/etc/passwd",
        "../x",
        "ui/../../x",
        "ui//x",
        "./x",
        "ui\\x",
        "a\u{0}b",
    ] {
        assert!(
            matches!(check_name(bad), Err(ArchiveError::UnsafePath(_))),
            "{bad:?}"
        );
    }
}

#[test]
fn a_project_reads_its_toml_composites_patterns_and_ui() {
    for read in [
        "project.toml",
        "snapshots.toml",
        "composites/kick.toml",
        "patterns/melody.toml",
        "interfaces/deck.toml",
        "ui/main.html",
        "ui/assets/a.png",
    ] {
        assert!(read_by_project(read), "{read}");
    }
    for not in [
        "notes.txt",
        "composites/a.txt",
        "composites/x/a.toml",
        "patterns/a.txt",
        "patterns/x/a.toml",
        "interfaces/x/a.toml",
        "renders/a.wav",
        "ui",
    ] {
        assert!(!read_by_project(not), "{not}");
    }
}

/// ADR 0038 §6 (amendment of 2026-11-01): the project id is the
/// comment's second line, never an entry: the same entries as `pack`'s,
/// the library version still read, an id that is not 32 lowercase hex
/// digits never read (nor written).
#[test]
fn the_project_id_is_in_the_comment_only() {
    let kick = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/kick");
    let plain = pack(&kick).unwrap();
    let id = "0123456789abcdef0123456789abcdef";
    let identified = pack_identified(&kick, Some(id)).unwrap();
    assert_ne!(plain, identified);
    assert!(packs_to(&kick, &identified).unwrap());
    assert_eq!(project_id(&identified).unwrap().as_deref(), Some(id));
    assert_eq!(project_id(&plain).unwrap(), None);
    assert_eq!(
        library_version(&identified).unwrap().as_deref(),
        Some(crate::Library::VERSION)
    );
    for bad in ["../../x", "0123456789ABCDEF0123456789ABCDEF", "abc"] {
        assert_eq!(pack_identified(&kick, Some(bad)).unwrap(), plain, "{bad}");
        assert!(
            comment_project_id(format!("signal-library 0.3\nproject {bad}").as_bytes()).is_none()
        );
    }
}
