use super::{FolderState, ProjectWatcher, is_presentation};
use std::fs;
use std::path::Path;

/// ADR 0035 §7: a project included from outside the host's folder is
/// watched too, its files named by the path the host reaches them by;
/// an include added by an edit is watched from then on.
#[test]
fn the_watcher_follows_the_projects_it_includes() {
    let base = std::env::temp_dir().join(format!("signal-watch-inc-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let (host, inc) = (base.join("host"), base.join("inc"));
    fs::create_dir_all(inc.join("patterns")).unwrap();
    fs::create_dir_all(&host).unwrap();
    fs::write(inc.join("project.toml"), "x").unwrap();
    fs::write(host.join("project.toml"), "[instances]\n").unwrap();
    let mut watcher = ProjectWatcher::new(&host).unwrap();
    fs::write(
        host.join("project.toml"),
        "[instances]\ndrums = { project = \"../inc\" }\n",
    )
    .unwrap();
    assert_eq!(
        watcher.changes().unwrap(),
        vec![Path::new("project.toml").to_path_buf()]
    );
    fs::write(inc.join("patterns/beat.toml"), "y").unwrap();
    assert_eq!(
        watcher.changes().unwrap(),
        vec![Path::new("../inc/patterns/beat.toml").to_path_buf()]
    );
    let before = FolderState::read(&host).unwrap();
    fs::write(inc.join("patterns/beat.toml"), "yz").unwrap();
    assert_ne!(
        FolderState::read(&host).unwrap(),
        before,
        "a load's cache sees it"
    );
    let _ = fs::remove_dir_all(&base);
}

#[test]
fn the_watcher_notices_changed_and_added_files_only() {
    let dir = std::env::temp_dir().join(format!("signal-watch-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("composites")).unwrap();
    fs::write(dir.join("project.toml"), "a").unwrap();
    let mut watcher = ProjectWatcher::new(&dir).unwrap();
    assert!(!watcher.poll().unwrap(), "nothing changed");
    fs::write(dir.join("project.toml"), "ab").unwrap();
    assert!(watcher.poll().unwrap(), "a changed file");
    assert!(!watcher.poll().unwrap());
    fs::write(dir.join("composites/voice.toml"), "x").unwrap();
    assert!(watcher.poll().unwrap(), "an added file");
    fs::write(dir.join(".hidden"), "x").unwrap();
    assert!(!watcher.poll().unwrap(), "hidden files are ignored");
    fs::remove_dir_all(&dir).unwrap();
}

/// External review (Codex), item 3: the watch says which files changed
/// (added, changed, removed), so a presentation-only change is told
/// from one a load reads.
#[test]
fn the_watcher_names_the_changed_files() {
    let dir = std::env::temp_dir().join(format!("signal-changes-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("ui")).unwrap();
    fs::write(dir.join("project.toml"), "a").unwrap();
    fs::write(dir.join("ui/old.css"), "a").unwrap();
    let mut watcher = ProjectWatcher::new(&dir).unwrap();
    assert!(watcher.changes().unwrap().is_empty());
    fs::write(dir.join("ui/app.css"), "x").unwrap();
    fs::write(dir.join("ui/main.html"), "x").unwrap();
    fs::remove_file(dir.join("ui/old.css")).unwrap();
    let changed = watcher.changes().unwrap();
    assert_eq!(
        changed,
        [
            Path::new("ui/app.css"),
            Path::new("ui/main.html"),
            Path::new("ui/old.css")
        ]
    );
    assert!(changed.iter().all(|f| is_presentation(f)));
    fs::write(dir.join("project.toml"), "ab").unwrap();
    assert_eq!(watcher.changes().unwrap(), [Path::new("project.toml")]);
    assert!(!is_presentation(Path::new("project.toml")));
    assert!(!is_presentation(Path::new("composites/ui.toml")));
    assert!(!is_presentation(Path::new("uix/a.css")));
    // The presentation files are no part of the folder's state.
    let state = FolderState::read(&dir).unwrap();
    fs::write(dir.join("ui/app.css"), "changed").unwrap();
    assert_eq!(FolderState::read(&dir).unwrap(), state);
    fs::write(dir.join("project.toml"), "abc").unwrap();
    assert_ne!(FolderState::read(&dir).unwrap(), state);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_accepted_write_is_not_reported_but_other_changes_are() {
    let dir = std::env::temp_dir().join(format!("signal-accept-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("composites")).unwrap();
    fs::write(dir.join("project.toml"), "a").unwrap();
    let mut watcher = ProjectWatcher::new(&dir).unwrap();
    fs::write(dir.join("project.toml"), "ab").unwrap();
    let stamp = watcher.stamp(Path::new("project.toml"));
    watcher.accept(Path::new("project.toml"), stamp);
    assert!(!watcher.poll().unwrap(), "the accepted write");
    fs::write(dir.join("composites/voice.toml"), "x").unwrap();
    fs::write(dir.join("project.toml"), "abc").unwrap();
    let stamp = watcher.stamp(Path::new("project.toml"));
    watcher.accept(Path::new("project.toml"), stamp);
    assert!(watcher.poll().unwrap(), "another file changed meanwhile");
    fs::write(dir.join("project.toml"), "abcd").unwrap();
    let stamp = watcher.stamp(Path::new("project.toml"));
    fs::write(dir.join("project.toml"), "abcde").unwrap();
    watcher.accept(Path::new("project.toml"), stamp);
    assert!(watcher.poll().unwrap(), "a change after the stamp");
    fs::remove_dir_all(&dir).unwrap();
}
