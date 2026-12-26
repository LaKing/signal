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

/// A comparison running on its own thread: the version of the folder it
/// was started for, and where its result (edited, and how long it took)
/// arrives.
#[derive(Debug)]
struct Job {
    version: u64,
    result: mpsc::Receiver<(bool, Duration)>,
}

/// Whether the working folder differs from `saved`, the archive it was
/// packed to when opened or saved; a folder that no longer packs
/// (project.toml gone) differs. Nothing is compressed
/// ([`archive::document_packs_to`]).
fn differs(working: &Path, saved: &[u8]) -> bool {
    archive::document_packs_to(working, saved).map_or(true, |same| !same)
}

/// A save's ticket: its result is told by it ([`Document::take_saved`]).
pub type Ticket = u64;

/// A finished save's result: the file it wrote, or why it did not.
pub type Saved = Result<PathBuf, String>;

/// How many times a save packs the folder again when a packing failed or
/// the folder changed while it was packed, before it writes the last
/// packing made (and the folder stays edited).
const SETTLE_TRIES: usize = 3;

/// A save asked for and not yet started: to the document's file as it is
/// when it starts (`None`), or Save As to `Some` file.
#[derive(Debug)]
struct Asked {
    ticket: Ticket,
    file: Option<PathBuf>,
    /// Whether a later Save to the same file may share it: one asked
    /// through [`Document::start_save`], whose result is told.
    shared: bool,
}

/// What a save's thread sends: the bytes written and whether the folder
/// still packed to them after they were packed (it did not change during
/// the packing), or why nothing was written.
type Packed = Result<(Vec<u8>, bool), String>;

/// A save running on its own thread: the folder's files as looked at when
/// it started, so that its completion clears *edited* only if nothing
/// changed since.
#[derive(Debug)]
struct Saving {
    ticket: Ticket,
    file: PathBuf,
    rename: bool,
    /// The project id written in the archive's comment (a Save As: the new
    /// file's own, fresh).
    id: String,
    look: Look,
    result: mpsc::Receiver<Packed>,
}

/// Packs `working` and writes it over `file` atomically: a save's work, on
/// its thread ([`settle`]). The bytes written are always one packing's, and
/// say whether that packing settled. Packed without the project's writer
/// lock (ADR 0040 §2): the working folder is this process's own, and
/// holding the lock for a whole pack would stall every writer.
fn pack_and_write(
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
/// ([`Document::refresh`] then compares it with what was written); when
/// none was made, the last error.
fn settle<E>(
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
type SaveHold = Arc<Hold>;
#[cfg(not(feature = "test-hooks"))]
#[derive(Debug, Clone)]
struct SaveHold;

#[cfg(feature = "test-hooks")]
fn no_hold() -> SaveHold {
    Arc::default()
}

#[cfg(not(feature = "test-hooks"))]
fn no_hold() -> SaveHold {
    SaveHold
}

#[cfg(feature = "test-hooks")]
fn held(hold: &SaveHold) {
    hold.wait();
}

#[cfg(not(feature = "test-hooks"))]
fn held(_: &SaveHold) {}

/// Test hooks: holds comparison threads after they compared and before
/// their result is sent, as if a comparison took long: a test sees one
/// pending, and its result arrive late (each waits at most 10 s).
#[cfg(feature = "test-hooks")]
#[derive(Debug, Default)]
struct Hold {
    held: std::sync::Mutex<bool>,
    changed: std::sync::Condvar,
    waiting: std::sync::atomic::AtomicUsize,
}

#[cfg(feature = "test-hooks")]
impl Hold {
    fn set(&self, held: bool) {
        *self.held.lock().unwrap_or_else(|e| e.into_inner()) = held;
        self.changed.notify_all();
    }

    fn wait(&self) {
        use std::sync::atomic::Ordering;
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self
            .changed
            .wait_timeout_while(held, Duration::from_secs(10), |held| *held);
        self.waiting.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What a working folder belongs to, written beside it (`<folder>.json`)
/// when it is made and after every save, removed with it: how the next open
/// of the file finds edits that were kept, or left by a crash.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    /// The `.signal` file, its links resolved.
    file: PathBuf,
    /// The SHA-256 of the file's bytes these edits were made on.
    on_disk: String,
}

/// `<working><suffix>`, beside the working folder.
fn beside(working: &Path, suffix: &str) -> PathBuf {
    let mut name = working.file_name().unwrap_or_default().to_owned();
    name.push(suffix);
    working.with_file_name(name)
}

/// The record of the working folder `working`.
fn record_path(working: &Path) -> PathBuf {
    beside(working, ".json")
}

/// The file locked while the working folder is in use ([`hold_folder`]).
fn held_path(working: &Path) -> PathBuf {
    beside(working, ".open")
}

fn resolved(file: &Path) -> PathBuf {
    fs::canonicalize(file).unwrap_or_else(|_| file.to_owned())
}

impl Record {
    fn read(path: &Path) -> Option<Record> {
        let value: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        Some(Record {
            file: PathBuf::from(value.get("file")?.as_str()?),
            on_disk: value.get("sha256")?.as_str()?.to_owned(),
        })
    }

    /// Best effort: without it the folder is still kept, only not found
    /// again by itself.
    fn write(&self, working: &Path) {
        let text = serde_json::json!({
            "file": self.file.to_string_lossy(),
            "sha256": self.on_disk,
        });
        let _ = archive::write_atomic(&record_path(working), text.to_string().as_bytes());
    }
}

/// Holds a working folder as in use, until dropped or the process ends
/// however it ends: a lock on a file beside it (the folder's own is the
/// project's writer lock, ADR 0040). Kept edits are never taken from a
/// Signal that still has them open. `None` when another holds it.
fn hold_folder(working: &Path) -> Option<fs::File> {
    let held = fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(held_path(working))
        .ok()?;
    held.try_lock().ok()?;
    Some(held)
}

/// Removes a working folder and its record.
fn remove_working(working: &Path) {
    let _ = fs::remove_dir_all(working);
    let _ = fs::remove_file(record_path(working));
    let _ = fs::remove_file(held_path(working));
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

    /// Save, waiting for it: the working folder packed and written over the
    /// file atomically, after the saves asked before it. For a caller that
    /// must have it done before it goes on (Open with "Save"); the control
    /// thread's Save is [`start_save`](Document::start_save).
    pub fn save(&mut self) -> Result<(), String> {
        let ticket = self.ask(None, false);
        self.wait_for(ticket)
    }

    /// Save As, waiting for it: written to `file`, which the project is from
    /// then on.
    pub fn save_as(&mut self, file: &Path) -> Result<(), String> {
        let ticket = self.ask(Some(file.to_owned()), false);
        self.wait_for(ticket)
    }

    /// Save on a thread of its own: never waits for the packing or the
    /// writing; its result is told by the ticket returned
    /// ([`take_saved`](Document::take_saved)). It packs the folder as it is
    /// when it starts, after the saves asked before it; a Save asked while
    /// another Save waits to start shares that one, which packs the folder
    /// later than either was asked. It clears *edited* only if the folder's
    /// files did not change from when it started and while it packed them.
    pub fn start_save(&mut self) -> Ticket {
        self.ask(None, true)
    }

    /// Save As `file` on a thread of its own, as
    /// [`start_save`](Document::start_save): the project is that file from
    /// when it is written.
    pub fn start_save_as(&mut self, file: &Path) -> Ticket {
        self.ask(Some(file.to_owned()), true)
    }

    /// Whether a save is running or waiting to start.
    pub fn saving(&self) -> bool {
        self.saving.is_some() || !self.asked.is_empty()
    }

    /// The results of the saves finished since they were last taken, in the
    /// order they finished (the order asked). Taken by
    /// [`refresh`](Document::refresh) and
    /// [`finish_saves`](Document::finish_saves).
    pub fn take_saved(&mut self) -> Vec<(Ticket, Saved)> {
        std::mem::take(&mut self.saved_results)
    }

    /// Waits for every save asked to finish, keeping their results for
    /// [`take_saved`](Document::take_saved): before a decision on the
    /// folder, and before it is removed.
    pub fn finish_saves(&mut self) {
        while self.saving() {
            self.wait_save();
        }
    }

    fn ask(&mut self, file: Option<PathBuf>, shared: bool) -> Ticket {
        if shared
            && let Some(last) = self.asked.back()
            && last.shared
            && last.file == file
        {
            return last.ticket;
        }
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.asked.push_back(Asked {
            ticket,
            file,
            shared,
        });
        self.next_save();
        ticket
    }

    /// Waits for the save `ticket` (and those asked before it); its result.
    fn wait_for(&mut self, ticket: Ticket) -> Result<(), String> {
        loop {
            if let Some(at) = self.saved_results.iter().position(|(t, _)| *t == ticket) {
                return self.saved_results.remove(at).1.map(|_| ());
            }
            if !self.saving() {
                return Err(format!("{} was not saved", self.file.display()));
            }
            self.wait_save();
        }
    }

    /// Waits for the running save to finish, and starts the next.
    fn wait_save(&mut self) {
        match &self.saving {
            Some(job) => {
                let outcome = job.result.recv().map_err(|_| ());
                self.finish_save(outcome);
            }
            None => self.next_save(),
        }
    }

    /// The running save's result, if it has finished.
    fn collect_save(&mut self) {
        let Some(job) = &self.saving else {
            return;
        };
        let outcome = match job.result.try_recv() {
            Ok(outcome) => Ok(outcome),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(()),
        };
        self.finish_save(outcome);
    }

    /// Takes the running save's outcome (`Err(())`: its thread ended without
    /// one) and starts the next save asked. The file holds what was written,
    /// whatever changed since, so the folder is compared with that from now
    /// on; *edited* is cleared only if the folder's files are as they were
    /// when the save started and its packing settled. Otherwise the folder
    /// stays edited until a comparison with what was written, due at once,
    /// says otherwise.
    fn finish_save(&mut self, outcome: Result<Packed, ()>) {
        let Some(job) = self.saving.take() else {
            return;
        };
        let result = match outcome {
            Ok(Ok((bytes, settled))) => {
                if job.rename {
                    self.file = job.file.clone();
                }
                if job.rename {
                    self.identities.push((job.file.clone(), job.id.clone()));
                }
                self.id = Some(job.id.clone());
                self.on_disk = sha256_hex(&bytes);
                self.saved = Arc::new(bytes);
                self.record();
                // A comparison still running compared with the old content.
                self.version += 1;
                self.looked = Some(Instant::now());
                self.compared = Instant::now();
                let current = look(&self.working);
                let unchanged = settled && current == job.look;
                self.look = current;
                self.edited = !unchanged;
                self.wanted = !unchanged;
                Ok(job.file)
            }
            Ok(Err(message)) => Err(message),
            Err(()) => Err(format!(
                "{} was not saved: the save ended without a result",
                job.file.display()
            )),
        };
        self.saved_results.push((job.ticket, result));
        self.next_save();
    }

    /// Starts the next save asked when none is running (here, when no
    /// thread can be made).
    fn next_save(&mut self) {
        while self.saving.is_none() {
            let Some(asked) = self.asked.pop_front() else {
                return;
            };
            let rename = asked.file.is_some();
            let file = asked.file.unwrap_or_else(|| self.file.clone());
            // A Save As makes another project file: its own id.
            let id = match (&self.id, rename) {
                (Some(id), false) => id.clone(),
                _ => crate::local_state::fresh_id(&file),
            };
            let written = id.clone();
            // Looked at before it packs: a change from here on keeps the
            // folder edited.
            let started = look(&self.working);
            let (send, result) = mpsc::sync_channel(1);
            let working = self.working.clone();
            let target = file.clone();
            let hold = self.save_hold.clone();
            // A Save to the document's file checks that nobody else wrote
            // it since; a Save As writes the file the person chose.
            let expect = (!rename).then(|| self.on_disk.clone());
            let checked = expect.clone();
            let spawned = thread::Builder::new()
                .name("signal-save".to_owned())
                .spawn(move || {
                    let _ = send.send(pack_and_write(
                        &working,
                        &target,
                        &written,
                        checked.as_deref(),
                        &hold,
                    ));
                });
            let made = spawned.is_ok();
            let packed = (!made)
                .then(|| pack_and_write(&self.working, &file, &id, expect.as_deref(), &no_hold()));
            self.saving = Some(Saving {
                ticket: asked.ticket,
                file,
                rename,
                id,
                look: started,
                result,
            });
            if let Some(packed) = packed {
                self.finish_save(Ok(packed));
            }
        }
    }

    /// Test hooks: holds (or releases) save threads after they packed and
    /// before they write (each waits at most 10 s).
    #[cfg(feature = "test-hooks")]
    pub fn hold_saves(&self, held: bool) {
        self.save_hold.set(held);
    }

    /// Test hooks: what releases held save threads from another thread
    /// (while this one waits for a save, in a close).
    #[cfg(feature = "test-hooks")]
    pub fn save_releaser(&self) -> impl FnOnce() + Send + 'static {
        let hold = Arc::clone(&self.save_hold);
        move || hold.set(false)
    }

    /// Test hooks: how many save threads are held now.
    #[cfg(feature = "test-hooks")]
    pub fn saves_held(&self) -> usize {
        self.save_hold
            .waiting
            .load(std::sync::atomic::Ordering::SeqCst)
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

/// The working folders under `root` recorded as `file`'s, newest change
/// first, with when that was.
fn kept_folders(file: &Path, root: &Path) -> Vec<(SystemTime, PathBuf, Record)> {
    let mut found: Vec<_> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter_map(|working| {
            let record = Record::read(&record_path(&working))?;
            if record.file != file {
                return None;
            }
            let changed = look(&working).into_iter().filter_map(|(_, _, at)| at).max();
            Some((changed.unwrap_or(SystemTime::UNIX_EPOCH), working, record))
        })
        .collect();
    found.sort_by(|a, b| (b.0, &b.1).cmp(&(a.0, &a.1)));
    found
}

/// How long ago, for a message: " from 5 minutes ago".
fn ago(elapsed: Duration) -> String {
    let minutes = elapsed.as_secs() / 60;
    let (n, unit) = match minutes {
        0 => return " from a moment ago".to_owned(),
        1..60 => (minutes, "minute"),
        60..1440 => (minutes / 60, "hour"),
        _ => (minutes / 1440, "day"),
    };
    format!(" from {n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packings that fail, or do not check, are tried again within the
    /// bound; the first that checks is settled.
    #[test]
    fn a_failed_or_changed_packing_is_tried_again() {
        let mut tries = 0;
        let packed = settle(
            || {
                tries += 1;
                if tries <= 2 {
                    Err("gone")
                } else {
                    Ok(vec![tries])
                }
            },
            |bytes| bytes == [4],
        );
        assert_eq!(packed, Ok((vec![4], true)));
        assert_eq!(tries, 4);
    }

    /// A folder that never settles: at most `SETTLE_TRIES + 1` packings, the
    /// last one made written unsettled; one that never packs fails.
    #[test]
    fn a_packing_that_never_settles_is_unsettled() {
        let mut tries = 0u8;
        let packed = settle(
            || -> Result<Vec<u8>, &str> {
                tries += 1;
                Ok(vec![tries])
            },
            |_| false,
        );
        let last = u8::try_from(SETTLE_TRIES + 1).unwrap();
        assert_eq!(packed, Ok((vec![last], false)));
        assert_eq!(tries, last);

        // The last packing failed: the last one made.
        let mut tries = 0;
        let packed = settle(
            || {
                tries += 1;
                if tries > SETTLE_TRIES {
                    Err("gone")
                } else {
                    Ok(vec![1])
                }
            },
            |_| false,
        );
        assert_eq!(packed, Ok((vec![1], false)));

        let failed = settle(|| Err::<Vec<u8>, _>("gone"), |_| true);
        assert_eq!(failed, Err("gone"));
    }

    /// A save whose packing did not settle keeps the folder edited, though
    /// its files look as when it started, and asks for a comparison with
    /// what it wrote.
    #[test]
    fn an_unsettled_save_keeps_the_folder_edited() {
        let base = std::env::temp_dir().join(format!("signal-ui-unsettled-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let pulse = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/pulse");
        let file = base.join("pulse.signal");
        archive::write_atomic(&file, &archive::pack(&pulse).unwrap()).unwrap();
        for settled in [false, true] {
            let mut document = Document::open(&file, &base.join("Open")).unwrap();
            let bytes = archive::pack(document.working()).unwrap();
            let (_, result) = mpsc::sync_channel(1);
            document.saving = Some(Saving {
                ticket: 7,
                file: file.clone(),
                rename: false,
                id: "0123456789abcdef0123456789abcdef".to_owned(),
                look: look(document.working()),
                result,
            });
            document.finish_save(Ok(Ok((bytes, settled))));
            assert_eq!(document.take_saved(), vec![(7, Ok(file.clone()))]);
            assert_eq!(document.edited(), !settled, "settled {settled}");
            assert_eq!(document.wanted, !settled);
            document.close(true);
        }
        fs::remove_dir_all(&base).unwrap();
    }
}
