//! A `.signal` project opened in Signal.app (M2.8-12, ADR 0025): the file,
//! and the working folder it is unpacked into under
//! `~/Library/Application Support/Signal/Open/`, where live edits, live
//! reload and the panel work as on any project folder. The project is
//! *edited* while that folder packs to other bytes than the file held when
//! it was opened or last saved. Save writes the archive back atomically;
//! closing removes the working folder, unless it is edited and the edits
//! were not let go, so edits are never lost silently: the next open of the
//! same file takes them up again ([`Document::open_kept`]). A project linked
//! from outside is copied into the file when it is saved
//! ([`archive::pack_document`]). Control-thread code;
//! the display's content comparisons run on a thread of their own, one at
//! a time, and a result counts only if nothing changed since it started.
//! Saves too (audit: a 64 MiB asset held the control thread 728 ms): each
//! packs and writes on a thread of its own, one at a time in the order
//! asked, and clears *edited* only if the folder did not change since it
//! started. Every save writes the project's id in the archive's comment
//! (never an entry), by which its machine-local state is found again
//! (`crate::local_state`, ADR 0038 §6's amendment of 2026-11-01); a Save As
//! writes a fresh one.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use signal_project::archive::{self, ArchiveError};

use crate::panel_write::sha256_hex;

mod record;
mod saves;
mod saving;
#[cfg(test)]
mod tests;

use record::{Record, ago, hold_folder, kept_folders, remove_working, resolved};
#[cfg(feature = "test-hooks")]
use saving::Hold;
use saving::{Asked, Job, SaveHold, Saving, differs, no_hold};
pub use saving::{Saved, Ticket};

/// How often a refresh looks at the working folder's files.
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// How often a refresh compares the working folder's content with the file
/// even when no file's size or time changed (an edit can keep both): at
/// least every 2 s, and no more often than twenty times the last comparison
/// took, so a large project's display poll keeps a core busy at most about
/// 5 % of the time. The comparison runs on its own thread, so the control
/// thread never waits for it. Decisions compare at once ([`Document::check`]).
pub const COMPARE_EVERY: Duration = Duration::from_secs(2);

/// Where opened `.signal` files are unpacked: `Signal/Open` beside the
/// Setup's default place, `~/Library/Application Support/Signal/`.
pub fn open_root(home: Option<OsString>) -> Option<PathBuf> {
    let home = home.filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join("Library/Application Support/Signal/Open"))
}

/// The name a project is shown and saved by: a file's stem, a folder's name.
pub fn project_name(path: &Path) -> String {
    let named = if archive::is_project_file(path) {
        path.file_stem()
    } else {
        path.file_name()
    };
    named.map_or_else(
        || "Untitled".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// The working folder's files, as a cheap look: paths, sizes, change times.
pub(crate) type Look = Vec<(PathBuf, u64, Option<SystemTime>)>;

pub(crate) fn look(dir: &Path) -> Look {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_owned()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.metadata() {
                Ok(meta) if meta.is_dir() => pending.push(path),
                Ok(meta) => found.push((path, meta.len(), meta.modified().ok())),
                Err(_) => {}
            }
        }
    }
    found.sort();
    found
}

fn reason(file: &Path) -> impl FnOnce(ArchiveError) -> String + '_ {
    move |error| match error {
        error @ ArchiveError::Io { .. } => error.to_string(),
        error => format!("{} was not opened: {error}", file.display()),
    }
}

/// An opened `.signal` file and its working folder.
#[derive(Debug)]
pub struct Document {
    /// The working folder's lock ([`hold_folder`]).
    _held: Option<fs::File>,
    file: PathBuf,
    working: PathBuf,
    /// The project's id (ADR 0038 §6, amendment of 2026-11-01): the one the
    /// file records, else the one the host gives it ([`Document::set_id`]);
    /// every save writes it into the archive's comment, a Save As a fresh
    /// one for the new file.
    id: Option<String>,
    /// What the working folder packed to when opened or last saved; shared
    /// with a comparison's thread.
    saved: Arc<Vec<u8>>,
    /// The SHA-256 of the file's bytes as opened or last written here: a
    /// Save to the file is refused when it holds other bytes
    /// ([`conflict`]).
    on_disk: String,
    look: Look,
    looked: Option<Instant>,
    /// When the content was last compared, and how long that took.
    compared: Instant,
    cost: Duration,
    edited: bool,
    /// Counts what can make a comparison stale: a change of the folder's
    /// files seen by a look, a comparison made at once, a save. A result
    /// counts only for the version it was started for.
    version: u64,
    /// Whether this version still needs a comparison.
    wanted: bool,
    /// The comparison running, at most one.
    job: Option<Job>,
    /// The save running, at most one, and those asked after it, in order.
    saving: Option<Saving>,
    asked: VecDeque<Asked>,
    /// Finished saves' results, until taken.
    saved_results: Vec<(Ticket, Saved)>,
    /// Each Save As written since last taken, in order: the new file and
    /// its id ([`Document::take_identities`]).
    identities: Vec<(PathBuf, String)>,
    next_ticket: Ticket,
    save_hold: SaveHold,
    #[cfg(feature = "test-hooks")]
    hold: Arc<Hold>,
}

impl Document {
    /// Unpacks `file` into a new working folder under `root`; a refused
    /// archive makes nothing, and the error names the reason.
    pub fn open(file: &Path, root: &Path) -> Result<Document, String> {
        let bytes = archive::read_archive(file).map_err(reason(file))?;
        let working =
            archive::unique_folder(root, &project_name(file)).map_err(|e| e.to_string())?;
        if let Err(error) = archive::unpack(&bytes, &working) {
            let _ = fs::remove_dir_all(&working);
            return Err(reason(file)(error));
        }
        // What the file means, as this reader packs it: an archive written
        // by another tool is not edited merely by being opened.
        let saved = match archive::pack(&working) {
            Ok(saved) => saved,
            Err(error) => {
                let _ = fs::remove_dir_all(&working);
                return Err(reason(file)(error));
            }
        };
        let held = hold_folder(&working);
        let document = Document::over(file, working, &bytes, saved, held);
        document.record();
        Ok(document)
    }

    /// Opens `file` as [`open`](Document::open), or takes up again the
    /// newest edits of it that were kept, or left by a crash, and were made
    /// on the bytes the file holds now: its working folder as it was, still
    /// edited (Revert to Saved gives the file back). The message says so,
    /// and names edits made on another version of the file, which stay
    /// where they are. A folder left with no edits is removed.
    pub fn open_kept(file: &Path, root: &Path) -> Result<(Document, Option<String>), String> {
        let bytes = archive::read_archive(file).map_err(reason(file))?;
        let sha256 = sha256_hex(&bytes);
        let name = project_name(file);
        let mut others = None;
        for (at, working, record) in kept_folders(&resolved(file), root) {
            let Some(held) = hold_folder(&working) else {
                continue;
            };
            if record.on_disk != sha256 {
                others.get_or_insert(working);
                continue;
            }
            match archive::document_packs_to(&working, &bytes) {
                Ok(true) => remove_working(&working),
                Ok(false) => {
                    let mut document =
                        Document::over(file, working, &bytes, bytes.clone(), Some(held));
                    document.edited = true;
                    let when = at.elapsed().map(ago).unwrap_or_default();
                    return Ok((
                        document,
                        Some(format!(
                            "the unsaved edits of {name}{when} are back: Save keeps them, Revert to Saved returns to the file"
                        )),
                    ));
                }
                // Half written, or its links gone: not opened in place of a
                // file that opens.
                Err(_) => {
                    others.get_or_insert(working);
                }
            }
        }
        let document = Document::open(file, root)?;
        Ok((
            document,
            others.map(|folder| {
                format!(
                    "unsaved edits of an earlier version of {name} are kept in {}",
                    folder.display()
                )
            }),
        ))
    }

    /// Writes the working folder's [`Record`].
    fn record(&self) {
        Record {
            file: resolved(&self.file),
            on_disk: self.on_disk.clone(),
        }
        .write(&self.working);
    }

    /// The document of `file`, holding `bytes`, over the folder `working`.
    fn over(
        file: &Path,
        working: PathBuf,
        bytes: &[u8],
        saved: Vec<u8>,
        held: Option<fs::File>,
    ) -> Document {
        Document {
            _held: held,
            id: archive::project_id(bytes).ok().flatten(),
            file: file.to_owned(),
            on_disk: sha256_hex(bytes),
            look: look(&working),
            working,
            saved: Arc::new(saved),
            looked: Some(Instant::now()),
            compared: Instant::now(),
            cost: Duration::ZERO,
            edited: false,
            version: 0,
            wanted: false,
            job: None,
            saving: None,
            asked: VecDeque::new(),
            saved_results: Vec::new(),
            identities: Vec::new(),
            next_ticket: 1,
            save_hold: no_hold(),
            #[cfg(feature = "test-hooks")]
            hold: Arc::default(),
        }
    }

    /// The `.signal` file.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The Save As written since last taken, in order: each new file and
    /// its fresh id (the host copies the machine-local state along them).
    pub fn take_identities(&mut self) -> Vec<(PathBuf, String)> {
        std::mem::take(&mut self.identities)
    }

    /// The project id: the file's, or the one given ([`Document::set_id`]);
    /// after a Save As, the new file's.
    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    /// The project id the next saves write, for a file that records none
    /// (`crate::local_state::resolve` finds it); one the file records is
    /// kept.
    pub fn set_id(&mut self, id: &str) {
        if self.id.is_none() && archive::valid_project_id(id) {
            self.id = Some(id.to_owned());
        }
    }

    /// The working folder.
    pub fn working(&self) -> &Path {
        &self.working
    }

    /// The project's name: the file's stem.
    pub fn name(&self) -> String {
        project_name(&self.file)
    }

    /// Whether the working folder differs from the file, as last refreshed.
    pub fn edited(&self) -> bool {
        self.edited
    }

    /// What the window shows; never waits for a comparison (a decision uses
    /// [`check`](Document::check)). Takes a finished comparison's result,
    /// looks at the working folder at most every 250 ms, and starts a
    /// comparison on its own thread when its files changed, or when
    /// [`COMPARE_EVERY`] (stretched for a large project) has passed. A change
    /// of the files counts as edited at once, until a comparison of the
    /// folder as changed says otherwise; a comparison started before a
    /// change is stale and let go. Returns whether it is edited.
    pub fn refresh(&mut self) -> bool {
        self.collect_save();
        self.collect();
        if !self.looked.is_some_and(|at| at.elapsed() < LOOK_EVERY) {
            self.looked = Some(Instant::now());
            let current = look(&self.working);
            if current != self.look {
                self.look = current;
                self.changed();
            }
        }
        if self.compared.elapsed() >= COMPARE_EVERY.max(self.cost * 20) {
            self.wanted = true;
        }
        if self.wanted && self.job.is_none() {
            self.start();
        }
        self.edited
    }

    /// The folder's files changed: edited, until compared again.
    fn changed(&mut self) {
        self.version += 1;
        self.edited = true;
        self.wanted = true;
    }

    /// A finished comparison's result, if it is not stale: one whose files
    /// changed while it ran (looked at again here) counts as a change.
    fn collect(&mut self) {
        let Some(job) = &self.job else {
            return;
        };
        let (edited, cost) = match job.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            // Its thread ended without a result: edited, as for a folder
            // that does not pack, until the next comparison is due.
            Err(mpsc::TryRecvError::Disconnected) => {
                self.job = None;
                self.edited = true;
                self.wanted = false;
                self.compared = Instant::now();
                return;
            }
        };
        let version = job.version;
        self.job = None;
        self.compared = Instant::now();
        self.cost = cost;
        if version != self.version {
            return;
        }
        self.looked = Some(Instant::now());
        let current = look(&self.working);
        if current != self.look {
            self.look = current;
            self.changed();
            return;
        }
        self.edited = edited;
        self.wanted = false;
    }

    /// Starts a comparison of the current version on its own thread (here,
    /// when no thread can be made).
    fn start(&mut self) {
        let (send, result) = mpsc::sync_channel(1);
        let working = self.working.clone();
        let saved = Arc::clone(&self.saved);
        #[cfg(feature = "test-hooks")]
        let hold = Arc::clone(&self.hold);
        let spawned = thread::Builder::new()
            .name("signal-document".to_owned())
            .spawn(move || {
                let started = Instant::now();
                let edited = differs(&working, &saved);
                let cost = started.elapsed();
                #[cfg(feature = "test-hooks")]
                hold.wait();
                let _ = send.send((edited, cost));
            });
        match spawned {
            Ok(_) => {
                self.job = Some(Job {
                    version: self.version,
                    result,
                });
            }
            Err(_) => self.compare(),
        }
    }

    /// Compares the working folder's content with the file now, whatever
    /// its files' sizes and times say: before every decision that may
    /// discard or replace it (a prompt, Open, close). A comparison still
    /// running is stale from then on.
    pub fn check(&mut self) -> bool {
        self.looked = Some(Instant::now());
        self.look = look(&self.working);
        self.version += 1;
        self.compare();
        self.edited
    }

    fn compare(&mut self) {
        let started = Instant::now();
        self.edited = differs(&self.working, &self.saved);
        self.wanted = false;
        self.compared = Instant::now();
        self.cost = started.elapsed();
    }

    /// Test hooks: holds (or releases) comparison threads before they send
    /// their result.
    #[cfg(feature = "test-hooks")]
    pub fn hold_comparisons(&self, held: bool) {
        self.hold.set(held);
    }

    /// Test hooks: how many comparison threads are held now.
    #[cfg(feature = "test-hooks")]
    pub fn comparisons_held(&self) -> usize {
        self.hold.waiting.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Test hooks: whether a comparison is running (or its result not yet
    /// taken).
    #[cfg(feature = "test-hooks")]
    pub fn comparing(&self) -> bool {
        self.job.is_some()
    }

    /// Closes the document: its working folder is removed, unless it is
    /// edited and `discard` is false; then it is kept, and returned. The
    /// saves asked are finished first, so that none reads a folder being
    /// removed and one that saved the edits lets it go; their results are
    /// not told (a caller that tells them takes them after
    /// [`finish_saves`](Document::finish_saves)).
    pub fn close(mut self, discard: bool) -> Option<PathBuf> {
        self.finish_saves();
        if !discard && self.check() {
            return Some(self.working);
        }
        remove_working(&self.working);
        None
    }
}
