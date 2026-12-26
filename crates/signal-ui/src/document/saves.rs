//! A document's saves: asked, run one at a time, and collected.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Instant;

use super::saving::{Asked, Packed, Saved, Saving, Ticket, no_hold, pack_and_write};
use super::{Document, look};
use crate::panel_write::sha256_hex;

impl Document {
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
    pub(super) fn collect_save(&mut self) {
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
    pub(super) fn finish_save(&mut self, outcome: Result<Packed, ()>) {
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
}
