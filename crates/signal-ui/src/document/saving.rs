//! A document packed and written on a thread of its own.

use std::fs;
use std::path::{Path, PathBuf};
#[cfg(feature = "test-hooks")]
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use signal_project::archive::{self, ArchiveError};

use super::Look;
use crate::panel_write::sha256_hex;

/// A comparison running on its own thread: the version of the folder it
/// was started for, and where its result (edited, and how long it took)
/// arrives.
#[derive(Debug)]
pub(super) struct Job {
    pub(super) version: u64,
    pub(super) result: mpsc::Receiver<(bool, Duration)>,
}

/// Whether the working folder differs from `saved`, the archive it was
/// packed to when opened or saved; a folder that no longer packs
/// (project.toml gone) differs. Nothing is compressed
/// ([`archive::document_packs_to`]).
pub(super) fn differs(working: &Path, saved: &[u8]) -> bool {
    archive::document_packs_to(working, saved).map_or(true, |same| !same)
}

/// A save's ticket: its result is told by it ([`Document::take_saved`](crate::document::Document::take_saved)).
pub type Ticket = u64;

/// A finished save's result: the file it wrote, or why it did not.
pub type Saved = Result<PathBuf, String>;

/// How many times a save packs the folder again when a packing failed or
/// the folder changed while it was packed, before it writes the last
/// packing made (and the folder stays edited).
pub(super) const SETTLE_TRIES: usize = 3;

/// A save asked for and not yet started: to the document's file as it is
/// when it starts (`None`), or Save As to `Some` file.
#[derive(Debug)]
pub(super) struct Asked {
    pub(super) ticket: Ticket,
    pub(super) file: Option<PathBuf>,
    /// Whether a later Save to the same file may share it: one asked
    /// through [`Document::start_save`](crate::document::Document::start_save), whose result is told.
    pub(super) shared: bool,
}

/// What a save's thread sends: the bytes written and whether the folder
/// still packed to them after they were packed (it did not change during
/// the packing), or why nothing was written.
pub(super) type Packed = Result<(Vec<u8>, bool), String>;

/// A save running on its own thread: the folder's files as looked at when
/// it started, so that its completion clears *edited* only if nothing
/// changed since.
#[derive(Debug)]
pub(super) struct Saving {
    pub(super) ticket: Ticket,
    pub(super) file: PathBuf,
    pub(super) rename: bool,
    /// The project id written in the archive's comment (a Save As: the new
    /// file's own, fresh).
    pub(super) id: String,
    pub(super) look: Look,
    pub(super) result: mpsc::Receiver<Packed>,
}

/// Packs `working` and writes it over `file` atomically: a save's work, on
/// its thread ([`settle`]). The bytes written are always one packing's, and
/// say whether that packing settled. Packed without the project's writer
/// lock (ADR 0040 §2): the working folder is this process's own, and
/// holding the lock for a whole pack would stall every writer.
pub(super) fn pack_and_write(
    working: &Path,
    file: &Path,
    id: &str,
    expect: Option<&str>,
    hold: &SaveHold,
) -> Packed {
    let failed = |e: ArchiveError| format!("{} was not saved: {e}", file.display());
    let (bytes, settled) = settle(
        || archive::pack_document(working, Some(id)),
        |bytes| archive::document_packs_to(working, bytes).is_ok_and(|same| same),
    )
    .map_err(failed)?;
    held(hold);
    if let Some(expect) = expect {
        conflict(file, expect)?;
    }
    // Through a link, the file it names (the link stays one).
    let target = fs::canonicalize(file).unwrap_or_else(|_| file.to_owned());
    archive::write_atomic(&target, &bytes).map_err(failed)?;
    Ok((bytes, settled))
}

/// A Save's check (review 2026-11-01): the file still holds what this
/// document opened or last wrote (`expect`, its SHA-256), else another
/// writer changed it and nothing is written: both the file and the
/// working folder keep what they hold. A file removed meanwhile is written
/// again (nothing is lost). Checked just before the write: a writer that
/// lands between the check and the rename is not seen.
fn conflict(file: &Path, expect: &str) -> Result<(), String> {
    match fs::read(file) {
        Ok(bytes) if sha256_hex(&bytes) != expect => Err(format!(
            "{} was not saved: it changed since it was opened or last saved here (another Signal or tool wrote it); the file keeps that version and the working folder keeps these edits (Save As writes them to another file, Revert to Saved opens the file's version)",
            file.display()
        )),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("{} was not saved: {error}", file.display())),
    }
}

/// A packing of a folder that may change while it is packed: `pack` is
/// tried at most `SETTLE_TRIES + 1` times, and each packing made is
/// checked with `same` (the folder still packs to it). The first that
/// checks is settled. A packing that fails (a file removed between the
/// listing and its read, as an editor that deletes and creates again does)
/// or does not check is tried again; when none checks, the last one made is
/// returned unsettled, and the save keeps the folder *edited*
/// ([`Document::refresh`](crate::document::Document::refresh) then compares it with what was written); when
/// none was made, the last error.
pub(super) fn settle<E>(
    mut pack: impl FnMut() -> Result<Vec<u8>, E>,
    mut same: impl FnMut(&[u8]) -> bool,
) -> Result<(Vec<u8>, bool), E> {
    let mut made = None;
    for _ in 0..SETTLE_TRIES {
        match pack() {
            Ok(bytes) if same(&bytes) => return Ok((bytes, true)),
            Ok(bytes) => made = Some(bytes),
            Err(_) => {}
        }
    }
    match (pack(), made) {
        (Ok(bytes), _) => {
            let settled = same(&bytes);
            Ok((bytes, settled))
        }
        (Err(_), Some(bytes)) => Ok((bytes, false)),
        (Err(e), None) => Err(e),
    }
}

/// Test hooks: what holds a save after it packed and before it writes
/// (nothing without them).
#[cfg(feature = "test-hooks")]
pub(super) type SaveHold = Arc<Hold>;

#[cfg(not(feature = "test-hooks"))]
#[derive(Debug, Clone)]
pub(super) struct SaveHold;

#[cfg(feature = "test-hooks")]
pub(super) fn no_hold() -> SaveHold {
    Arc::default()
}

#[cfg(not(feature = "test-hooks"))]
pub(super) fn no_hold() -> SaveHold {
    SaveHold
}

#[cfg(feature = "test-hooks")]
pub(super) fn held(hold: &SaveHold) {
    hold.wait();
}

#[cfg(not(feature = "test-hooks"))]
pub(super) fn held(_: &SaveHold) {}

/// Test hooks: holds comparison threads after they compared and before
/// their result is sent, as if a comparison took long: a test sees one
/// pending, and its result arrive late (each waits at most 10 s).
#[cfg(feature = "test-hooks")]
#[derive(Debug, Default)]
pub(super) struct Hold {
    pub(super) held: std::sync::Mutex<bool>,
    pub(super) changed: std::sync::Condvar,
    pub(super) waiting: std::sync::atomic::AtomicUsize,
}

#[cfg(feature = "test-hooks")]
impl Hold {
    pub(super) fn set(&self, held: bool) {
        *self.held.lock().unwrap_or_else(|e| e.into_inner()) = held;
        self.changed.notify_all();
    }

    pub(super) fn wait(&self) {
        use std::sync::atomic::Ordering;
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self
            .changed
            .wait_timeout_while(held, Duration::from_secs(10), |held| *held);
        self.waiting.fetch_sub(1, Ordering::SeqCst);
    }
}
