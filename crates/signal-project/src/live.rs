//! Live edits from project files (ADR 0006, D17): [`ProjectWatcher`] notices
//! that a project folder's files changed, and [`send_edit`] turns a changed
//! project into commands on a real-time [`Controller`], recorded through a
//! [`LiveRecorder`]. Control-thread code: it allocates and does I/O.
use std::fmt;

mod edits;
#[cfg(test)]
mod sending;
mod swaps;
#[cfg(test)]
mod tests;
mod watcher;

pub use edits::{
    Bases, Both, EditError, check_edit, send_edit, send_edit_observed, send_edit_with_bases,
};
pub use swaps::{ReloadError, reload, reload_observed, reload_with_bases};
pub use watcher::{
    FileStamp, FolderState, ProjectWatcher, WATCH_INTERVAL_MS, include_dirs, is_presentation,
};

/// What [`send_edit`] sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Parameter `set`s (or ramps) sent.
    pub sets: usize,
    /// The plan version swapped to, if the edit was structural.
    pub swap: Option<u64>,
    /// Instances suspended for removal before the swap.
    pub removed: usize,
    /// Slots whose content was replaced (ADR 0037 §6): the swap above
    /// unloaded them, and [`load_swap`](Applied::load_swap) loaded the new
    /// content a frame later.
    pub replaced: usize,
    /// A Replace's second swap, which loads the new content.
    pub load_swap: Option<u64>,
    /// Commands refused after a swap went out (only a desynchronised
    /// Controller refuses then): what followed it was not sent, and the
    /// project returned as running is the last one swapped in. For a
    /// Replace whose load did not go out, the slots play empty.
    pub unfinished: bool,
}

/// What `--watch` reports: `applied a swap to version 3 (1 sets, 0 removed)`,
/// `applied 2 sets`, or `no change to apply`.
impl fmt::Display for Applied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.swap, self.load_swap) {
            (Some(version), Some(load)) => write!(
                f,
                "replaced {} slot content{}: unloaded by a swap to version {version}, loaded by a swap to version {load} ({} sets, {} removed)",
                self.replaced,
                if self.replaced == 1 { "" } else { "s" },
                self.sets,
                self.removed
            ),
            (Some(version), None) if self.unfinished && self.replaced > 0 => write!(
                f,
                "unloaded {} slot{} by a swap to version {version}, but the load could not be sent: the slot plays empty ({} sets, {} removed)",
                self.replaced,
                if self.replaced == 1 { "" } else { "s" },
                self.sets,
                self.removed
            ),
            (Some(version), _) if self.unfinished => write!(
                f,
                "applied a swap to version {version} ({} sets, {} removed), but the commands after it could not be sent",
                self.sets, self.removed
            ),
            (Some(version), _) => write!(
                f,
                "applied a swap to version {version} ({} sets, {} removed)",
                self.sets, self.removed
            ),
            (None, _) if self.sets == 0 => f.write_str("no change to apply"),
            (None, _) => write!(f, "applied {} sets", self.sets),
        }
    }
}
