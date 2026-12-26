//! A project that ends Signal while it opens at the start is not opened by
//! itself again the next time (the audits of 2026-12-15, P40): without this
//! the last project, once it crashes the app, keeps it from starting at all.
//!
//! The project's path is written beside the Setup ([`FILE`]) just before
//! Signal.app opens its last project, and removed once that has run for
//! [`SETTLED`], or Signal closed. A start that finds its last project's path
//! there opens nothing and says why; the file is gone then, so the start
//! after it, and File ▸ Open at any time, open the project.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The file's name, in the Setup file's folder.
pub const FILE: &str = "starting";

/// How long the project opened at the start has run before it counts as
/// opened.
pub const SETTLED: Duration = Duration::from_secs(5);

/// The guard of one start: the file is there while it is held.
#[derive(Debug)]
pub struct StartGuard {
    file: PathBuf,
    since: Instant,
}

impl StartGuard {
    /// Before `project` opens with the Setup at `setup_path`: held until it
    /// settled, or why it is not opened (the last start ended in it).
    pub fn enter(setup_path: &Path, project: &Path) -> Result<StartGuard, String> {
        let file = setup_path.with_file_name(FILE);
        let named = project.to_string_lossy();
        let ended = fs::read_to_string(&file).is_ok_and(|text| text == named);
        if ended {
            let _ = fs::remove_file(&file);
            return Err(format!(
                "Signal ended while it opened {named} the last time, so it was not opened: open it with File ▸ Open, or another project"
            ));
        }
        // Best effort: without the file the start is only not guarded.
        let _ = signal_project::transaction::write_atomic(&file, named.as_bytes());
        Ok(StartGuard {
            file,
            since: Instant::now(),
        })
    }

    /// Whether the project has run long enough.
    pub fn settled(&self) -> bool {
        self.since.elapsed() >= SETTLED
    }
}

/// Settled, or closed: only a start that ends in a panic, or without
/// running this at all, leaves the file.
impl Drop for StartGuard {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_file(&self.file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_that_ended_the_last_start_is_skipped_once() {
        let dir = std::env::temp_dir().join(format!("signal-start-guard-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let setup = dir.join("setup.toml");
        let (kick, bass) = (Path::new("/p/kick"), Path::new("/p/bass.signal"));
        // Closed in order: nothing is left.
        drop(StartGuard::enter(&setup, kick).unwrap());
        assert!(!dir.join(FILE).exists());
        // Ended without running anything.
        std::mem::forget(StartGuard::enter(&setup, kick).unwrap());
        let why = StartGuard::enter(&setup, kick).unwrap_err();
        assert!(why.contains("/p/kick"), "{why}");
        // The next start tries again; another project is never held up.
        std::mem::forget(StartGuard::enter(&setup, kick).unwrap());
        drop(StartGuard::enter(&setup, bass).unwrap());
        assert!(StartGuard::enter(&setup, kick).is_ok());
        fs::remove_dir_all(&dir).unwrap();
    }
}
