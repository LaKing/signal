//! The requests waiting for the project's writer lock (ADR 0048): how each
//! message is ordered against them, the project it names (ADR 0049), and
//! their run once the lock is free.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use signal_project::transaction;

use crate::server::Permit;

use super::Host;
use super::failure::{Failure, fail};

mod request;
#[cfg(test)]
mod tests;

pub(super) use request::{Job, Request, Waiting, WhenWaiting};

/// What the host does with a message ([`class_of`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Class {
    /// It changes the open project: it names the project it means, and a
    /// stale `generation` or `projectId` on it is refused (ADR 0049,
    /// [`Opening::admit`](super::opening::Opening::admit)).
    pub(super) mutation: bool,
    /// How it is ordered against the requests waiting for the lock.
    pub(super) order: Order,
}

/// What the host does with a message while requests wait for the lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Order {
    /// It writes the project's files: run holding the lock, or queued.
    Write,
    /// `project.save`: run at once unless it would have to wait (its
    /// corrections need the lock) or requests wait; queued then.
    Save,
    /// Queued behind any waiting request.
    Ordered,
    /// A live edit of `address`: queued only behind a request that can
    /// change that value.
    Live(String),
    /// Never queued (`ping`, `describe`, `stats`, subscriptions, reads, and
    /// a `note` or `trigger`, which no queued request can change).
    Free,
}

/// The class of the message `kind` (ADR 0048, 0049); a live edit's
/// address is read from `message` (none is `""`). File writes wait for
/// the lock; a Save, an open or a revert of the project waits behind every
/// queued request; a live edit waits only behind a queued request that can
/// change the same value; everything else (`ping`, `describe`, `stats`,
/// subscriptions, reads) never waits and changes nothing.
pub(super) fn class_of(kind: &str, message: &Value) -> Class {
    let (mutation, order) = match kind {
        // The messages that write the project's files under its writer lock
        // (ADR 0040): each runs holding it, or waits in the host's queue
        // while another writer holds it (ADR 0048), never on the control
        // thread.
        "schematic.move"
        | "schematic.reset"
        | "patch"
        | "commit"
        | "retry"
        | "snapshot.save"
        | "snapshot.restore"
        | "snapshot.delete"
        | "snapshot.undo"
        | "snapshot.move"
        | "snapshot.transition"
        | "snapshot.exclude"
        | "panel.write"
        | "pattern.write"
        | "file.write"
        | "vendor"
        | "stack.import" => (true, Order::Write),
        // Messages that save, revert or replace the open project: a stale
        // `generation` or `projectId` on one is refused as on any mutation
        // (ADR 0049), so a page of an earlier opening can neither discard
        // the new opening's edits nor save or switch it away.
        "project.save" => (true, Order::Save),
        // Kept behind every queued request (they save, open or revert the
        // project, so what was asked before them is done first).
        "project.open" | "project.revert" => (true, Order::Ordered),
        // The live edits that change a parameter's value at once: kept
        // behind a queued request that can change the same value, in the
        // client's order.
        // A `note` or `trigger` goes to an event input, whose value no
        // queued request changes (a commit, retry, restore or undo changes
        // parameters; an open or revert stops the run, ending its notes):
        // never held behind one, so a note off is never kept waiting while
        // its note sounds (review 2026-11-01).
        "trigger" | "note" => (true, Order::Free),
        "set" | "ramp" | "revert" => {
            let address = message.get("address").and_then(Value::as_str);
            (true, Order::Live(address.unwrap_or_default().to_owned()))
        }
        _ => (false, Order::Free),
    };
    Class { mutation, order }
}

/// How many file requests may wait for the writer lock at once; another is
/// refused (`busy`).
const WAITING_MAX: usize = 64;

/// The answer of a request still waiting at exit.
fn shutting_down() -> Failure {
    fail(
        "shutting-down",
        "not done: Signal is shutting down and another writer still holds the project's lock",
    )
}

/// How long an exit waits at most for another writer to release the
/// project's lock, so the requests queued behind it are written
/// ([`Host::drain_for_exit`]).
pub(super) const EXIT_WAIT: Duration = Duration::from_secs(2);

/// The requests waiting for the project's writer lock (ADR 0048), and how
/// long one waits for it before it fails.
pub(super) struct LockQueue {
    /// ADR 0048: the file requests waiting for
    /// another writer to release the project's lock, in order.
    pub(super) waiting: VecDeque<Waiting>,
    /// How long a request waits for the lock before it fails.
    pub(super) lock_wait: Duration,
}

impl Default for LockQueue {
    fn default() -> LockQueue {
        LockQueue {
            waiting: VecDeque::new(),
            lock_wait: transaction::LOCK_WAIT,
        }
    }
}

impl LockQueue {
    /// How many queued requests write the project's files (a file write, or
    /// the layout's): the edits not made yet, which an Open asks about and a
    /// Save made now would leave out. A queued live edit, Save, open or
    /// revert writes none.
    pub(super) fn writes_queued(&self) -> usize {
        self.waiting
            .iter()
            .filter(|w| match &w.job {
                Job::Message { kind, .. } => class_of(kind, &Value::Null).order == Order::Write,
                Job::Windows { .. } | Job::Unsaved { .. } => true,
                Job::Save { .. } => false,
            })
            .count()
    }

    /// Whether a queued request can change the value at `address`: a
    /// `commit`, `retry` or live edit of it, or a snapshot restore or undo,
    /// an open or a revert of the project (any value). A live edit of it
    /// then waits behind them, so the client's order holds for that value.
    pub(super) fn queued_for(&self, address: &str) -> bool {
        self.waiting.iter().any(|w| match &w.job {
            Job::Message {
                kind, address: a, ..
            } => match kind.as_str() {
                // A batch `commit` (`values`, no `address`) can change any.
                "commit" if a.is_none() => true,
                "commit" | "retry" => a.as_deref() == Some(address),
                k if matches!(class_of(k, &Value::Null).order, Order::Live(_)) => {
                    a.as_deref() == Some(address)
                }
                "snapshot.restore" | "snapshot.undo" => true,
                k => class_of(k, &Value::Null).order == Order::Ordered,
            },
            // The unsaved controls' write takes the values it finds when it
            // runs, so a live edit made meanwhile is in it.
            Job::Windows { .. } | Job::Unsaved { .. } | Job::Save { .. } => false,
        })
    }
}

impl Host {
    pub(super) fn handle(&mut self, client: u64, text: &str, permit: Option<Permit>) {
        let message: Value = match serde_json::from_str(text) {
            Ok(message) => message,
            Err(_) => {
                let error = json!({"type": "error", "code": "bad-message", "message": "not JSON"});
                return self.send_text(client, &error);
            }
        };
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        let kind = message
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        // ADR 0053: a project's panel acts only on its own project.
        if self.refuse_out_of_scope(client, &id, &kind) {
            return;
        }
        self.submit(Request::Message {
            client,
            id,
            text: text.to_owned(),
            kind,
            message,
            permit,
        });
    }

    /// Runs `request` now, or queues it behind the writer lock (ADR 0048):
    /// a request that writes the project's files runs holding the writer
    /// lock, taken without waiting; when another writer holds it (or
    /// requests wait already, to keep their order) it waits in the queue,
    /// not on this thread. A client's message naming another opening is
    /// refused first (ADR 0049).
    pub(super) fn submit(&mut self, request: Request) {
        // Every Save and Save As is the app's (a project of `signal ui` is
        // written straight to its files).
        let request = match request {
            Request::Save { done, .. } if self.app.is_none() => {
                return done(Err("not saved: only Signal.app saves a project (`signal ui` writes a project straight to its files)".to_owned()));
            }
            request => request,
        };
        if let Request::Save {
            when_waiting: WhenWaiting::Refuse,
            ..
        } = request
        {
            return self.save_or_refuse(request);
        }
        // The window's requests never wait for the lock on this thread.
        let _no_wait = (!matches!(request, Request::Message { .. }))
            .then(|| transaction::NoWait::enter(Duration::ZERO));
        if let Request::Message {
            client,
            id,
            kind,
            message,
            ..
        } = &request
            && let Err(failure) = self
                .opening
                .admit(class_of(kind, message).mutation, message)
        {
            let error = json!({
                "type": "error",
                "id": id,
                "code": failure.code,
                "message": failure.message,
            });
            return self.send_text(*client, &error);
        }
        match request.order() {
            Order::Write => {
                if self.queue.waiting.is_empty() {
                    match self.try_hold() {
                        Ok(Some(holding)) => {
                            self.execute(request);
                            drop(holding);
                            return;
                        }
                        Ok(None) => {}
                        // The writer's own `acquire` says why, at once.
                        Err(_) => return self.execute(request),
                    }
                }
                self.wait_for_lock(request.into_job(true));
            }
            Order::Save => {
                if self.queue.waiting.is_empty() && !self.save_must_wait() {
                    return self.execute(request);
                }
                self.wait_for_lock(request.into_job(true));
            }
            Order::Ordered if !self.queue.waiting.is_empty() => {
                self.wait_for_lock(request.into_job(false));
            }
            Order::Live(address) if self.queue.queued_for(&address) => {
                self.wait_for_lock(request.into_job(false));
            }
            _ => self.execute(request),
        }
    }

    /// A Save that is refused while requests wait for the writer lock
    /// ([`WhenWaiting::Refuse`]), else run now: a `.signal` project's Save,
    /// and any Save As (a folder project's packs its files too).
    fn save_or_refuse(&mut self, request: Request) {
        let save_as = matches!(
            request,
            Request::Save {
                save_as: Some(_),
                ..
            }
        );
        // A queued Save waits for the lock too: this one does not overtake it.
        let saves = self.queue.waiting.iter().any(|w| match &w.job {
            Job::Save { .. } => true,
            Job::Message { kind, .. } => kind == "project.save",
            Job::Windows { .. } | Job::Unsaved { .. } => false,
        });
        if (self.opening.document.is_some() || save_as) && (self.queue.writes_queued() > 0 || saves)
        {
            if let Request::Save { done, .. } = request {
                self.save_document_refused(done);
            }
            return;
        }
        self.execute(request);
    }

    /// Runs `request` now: a client's message answered, the layout written,
    /// the Save or Save As started (or, one refused while requests wait,
    /// written).
    fn execute(&mut self, request: Request) {
        match request {
            Request::Message {
                client,
                id,
                kind,
                message,
                ..
            } => {
                let ctx = self.write_ctx();
                self.respond(&ctx, client, id, &kind, &message);
            }
            Request::Windows { dir, edit, done } => {
                let ctx = self.write_ctx();
                done(self.write_windows_now(&ctx, &dir, edit));
            }
            Request::Unsaved { done } => {
                let ctx = self.write_ctx();
                done(self.write_unsaved_now(&ctx));
            }
            Request::Save {
                save_as,
                when_waiting,
                done,
            } => {
                let ctx = self.write_ctx();
                match (save_as, when_waiting) {
                    (Some(file), _) => self.save_as_now(&ctx, &file, done),
                    (None, WhenWaiting::Queue) => self.save_document_now(&ctx, done),
                    (None, WhenWaiting::Refuse) => self.save_document_here(&ctx, done),
                }
            }
        }
    }

    /// Whether a Save now would have to wait for the writer lock: its
    /// corrections are pending and another writer holds the lock.
    pub(super) fn save_must_wait(&self) -> bool {
        self.opening.document.is_some()
            && !self.pending_corrections().is_empty()
            && matches!(self.try_hold(), Ok(None))
    }

    /// Queues `job` until the project's writer lock is free
    /// ([`Host::run_waiting`]); refused at once (`busy`) when
    /// [`WAITING_MAX`] requests wait already.
    pub(super) fn wait_for_lock(&mut self, job: Job) {
        if self.queue.waiting.len() >= WAITING_MAX {
            let message = format!(
                "not done: {WAITING_MAX} requests already wait for another writer to release the project's lock; try again"
            );
            return self.answer_job(job, fail("busy", message));
        }
        // A request naming no project, queued behind an open or revert,
        // means the project open when it runs, not the one open now.
        let named = matches!(job, Job::Message { named: true, .. });
        let behind_an_open = self.queue.waiting.iter().any(|w| {
            matches!(&w.job, Job::Message { kind, .. } if class_of(kind, &Value::Null).order == Order::Ordered)
        });
        self.queue.waiting.push_back(Waiting {
            generation: (named || !behind_an_open).then_some(self.opening.generation),
            since: Instant::now(),
            job,
        });
    }

    /// Answers `job` with `failure`, unrun.
    fn answer_job(&mut self, job: Job, failure: Failure) {
        match job {
            Job::Message { client, id, .. } => {
                let error = json!({
                    "type": "error",
                    "id": id,
                    "code": failure.code,
                    "message": failure.message,
                });
                self.send_text(client, &error);
            }
            Job::Windows { done, .. } => done(Err(format!(
                "{} was not written: {}",
                crate::WINDOWS_FILE,
                failure.message
            ))),
            Job::Save { done, .. } | Job::Unsaved { done } => {
                done(Err(format!("not saved: {}", failure.message)));
            }
        }
    }

    /// Runs the requests waiting for the writer lock, in order, while it is
    /// free: each holding it, as [`Host::handle`] runs one. One that has
    /// waited the host's `lock_wait` runs without it, so its writer fails at
    /// once and says so (`write-failed`, as a writer that waited
    /// [`transaction::LOCK_WAIT`] did); one of a project no longer open
    /// (another was opened since it was queued) is refused unrun.
    pub(super) fn run_waiting(&mut self) {
        while let Some(front) = self.queue.waiting.front() {
            if front
                .generation
                .is_some_and(|g| g != self.opening.generation)
            {
                if let Some(stale) = self.queue.waiting.pop_front() {
                    let failure = fail(
                        "project-changed",
                        "not done: another project was opened while it waited for the writer lock",
                    );
                    self.answer_job(stale.job, failure);
                }
                continue;
            }
            // A live edit or an open kept in order needs no lock.
            let lock = !matches!(front.job, Job::Message { lock: false, .. });
            let holding = match lock.then(|| self.try_hold()) {
                None => None,
                Some(Ok(Some(holding))) => Some(holding),
                Some(Ok(None)) if front.since.elapsed() < self.queue.lock_wait => break,
                Some(Ok(None) | Err(_)) => None,
            };
            let Some(waiting) = self.queue.waiting.pop_front() else {
                break;
            };
            // Without the lock, the writer's `acquire` fails at once.
            let _no_wait = transaction::NoWait::enter(waiting.since.elapsed());
            match waiting.job {
                Job::Message {
                    client,
                    id,
                    text,
                    kind,
                    ..
                } => {
                    if let Ok(message) = serde_json::from_str::<Value>(&text) {
                        // The project it names, against the opening now;
                        // a panel's only while it is connected to its own
                        // project (ADR 0053).
                        let admitted = match self.scope_refuses(client, &kind) {
                            Some(failure) => Err(failure),
                            None => self
                                .opening
                                .admit(class_of(&kind, &message).mutation, &message),
                        };
                        match admitted {
                            Ok(()) => {
                                let ctx = self.write_ctx();
                                self.respond(&ctx, client, id, &kind, &message);
                            }
                            Err(failure) => {
                                let job = Job::Message {
                                    client,
                                    id,
                                    text: String::new(),
                                    kind,
                                    address: None,
                                    lock: false,
                                    named: true,
                                    permit: None,
                                };
                                self.answer_job(job, failure);
                            }
                        }
                    }
                }
                Job::Windows { dir, edit, done } => {
                    let ctx = self.write_ctx();
                    done(self.write_windows_now(&ctx, &dir, edit));
                }
                Job::Unsaved { done } => {
                    let ctx = self.write_ctx();
                    done(self.write_unsaved_now(&ctx));
                }
                Job::Save { save_as, done } => {
                    let ctx = self.write_ctx();
                    match save_as {
                        Some(file) => self.save_as_now(&ctx, &file, done),
                        None => self.save_document_now(&ctx, done),
                    }
                }
            }
            drop(holding);
        }
    }

    /// At exit (review 2026-11-01, the operator's policy): the requests
    /// waiting for the writer lock run as it comes free, within a bounded
    /// wait ([`EXIT_WAIT`], or the host's lock wait when shorter); every one
    /// still waiting then is answered, unrun, `shutting-down` (a client's
    /// error, the window's layout write and Save their `Err`), and how many
    /// is reported. Nothing waits silently past the exit.
    pub(super) fn drain_for_exit(&mut self) {
        // Only writes are drained: a queued open, revert or live edit is
        // answered unrun (an open at exit would replace the project being
        // closed; a live edit has nothing left to play).
        let mut answered = 0;
        let mut kept = VecDeque::new();
        for waiting in std::mem::take(&mut self.queue.waiting) {
            if matches!(waiting.job, Job::Message { lock: false, .. }) {
                answered += 1;
                self.answer_job(waiting.job, shutting_down());
            } else {
                kept.push_back(waiting);
            }
        }
        self.queue.waiting = kept;
        let until = Instant::now() + EXIT_WAIT.min(self.queue.lock_wait);
        loop {
            {
                let _no_wait = transaction::NoWait::enter(Duration::ZERO);
                self.run_waiting();
            }
            if self.queue.waiting.is_empty() || Instant::now() >= until {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let left: Vec<Waiting> = self.queue.waiting.drain(..).collect();
        let count = left.len() + answered;
        if count == 0 {
            return;
        }
        for waiting in left {
            self.answer_job(waiting.job, shutting_down());
        }
        self.messages.push(format!(
            "{count} request(s) waiting for another writer to release the project's lock were not done: shutting down"
        ));
    }

    /// Whether requests wait for the project's writer lock (the control
    /// loop then steps rather than sleeping in a wait).
    pub fn waiting(&self) -> bool {
        !self.queue.waiting.is_empty()
    }

    /// Test hooks: how long a request waits for the writer lock before it
    /// fails ([`transaction::LOCK_WAIT`] by default).
    #[cfg(feature = "test-hooks")]
    pub fn set_lock_wait(&mut self, wait: Duration) {
        self.queue.lock_wait = wait;
    }
}
