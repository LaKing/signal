//! What waits for the project's lock, and what is asked.

use std::path::PathBuf;
use std::time::Instant;

use serde_json::Value;

use super::{Order, class_of};
use crate::host::project_io::{SaveDone, WindowsEdit};
use crate::server::Permit;

/// A file request waiting for the project's writer lock: the opening it is
/// of, when it was queued, and what it does. `generation` is the opening
/// open when it was queued, or `None` for a request that names no project
/// queued behind an open or revert: it means the project open when it runs
/// (second review of batch 2, item 5).
pub(in crate::host) struct Waiting {
    pub(super) generation: Option<u64>,
    pub(super) since: Instant,
    pub(in crate::host) job: Job,
}

pub(in crate::host) enum Job {
    /// A client's message, answered when it runs: one that writes files
    /// (`lock`: it runs holding the writer lock), or one kept behind them
    /// in the client's order ([`class_of`]). `kind` and `address` say
    /// which values it can change ([`LockQueue::queued_for`](crate::host::queue::LockQueue::queued_for)).
    Message {
        client: u64,
        id: Value,
        text: String,
        kind: String,
        address: Option<String>,
        lock: bool,
        /// It carries a `generation` or `projectId` (ADR 0049): checked
        /// again when it runs.
        named: bool,
        /// A message over `MAX_MESSAGE` (a large `pattern.write`) keeps its
        /// share of the server's large-message budget while it waits, so
        /// the budget bounds what waits here too (second review, item 1).
        /// Held, never read: its drop gives the share back.
        #[allow(dead_code)]
        permit: Option<Permit>,
    },
    /// A Save or Save As of the open project ([`Host::save_document_then`](crate::host::Host::save_document_then),
    /// [`Host::save_as_then`](crate::host::Host::save_as_then)): run holding the lock, so its corrections
    /// are written first, after every file request queued before it.
    Save {
        save_as: Option<PathBuf>,
        done: SaveDone,
    },
    /// The window layout's write (app mode).
    Windows {
        dir: PathBuf,
        edit: WindowsEdit,
        done: SaveDone,
    },
    /// The unsaved controls' write ([`Host::write_unsaved_then`](crate::host::Host::write_unsaved_then)).
    Unsaved { done: SaveDone },
}

/// A request to the host, from any of its entry paths: a client's message
/// ([`Host::handle`](crate::host::Host::handle)), the window layout's write
/// ([`Host::write_windows_then`](crate::host::Host::write_windows_then)), the unsaved controls' write
/// ([`Host::write_unsaved_then`](crate::host::Host::write_unsaved_then)), and the window's Saves and Save As
/// ([`Host::save_document`](crate::host::Host::save_document), [`Host::save_document_then`](crate::host::Host::save_document_then),
/// [`Host::save_as_then`](crate::host::Host::save_as_then)). Each goes through [`Host::submit`](crate::host::Host::submit): run at
/// once, queued behind the writer lock, or (a Save that refuses to wait)
/// refused.
pub(in crate::host) enum Request {
    /// A client's message, parsed.
    Message {
        client: u64,
        id: Value,
        text: String,
        kind: String,
        message: Value,
        permit: Option<Permit>,
    },
    /// The window layout's write (app mode).
    Windows {
        dir: PathBuf,
        edit: WindowsEdit,
        done: SaveDone,
    },
    /// The unsaved controls' write (the prompt's Save).
    Unsaved { done: SaveDone },
    /// The window's Save or Save As of the open project: one op, which
    /// waits behind the requests waiting for the writer lock or is refused
    /// while they wait (`when_waiting`).
    Save {
        save_as: Option<PathBuf>,
        when_waiting: WhenWaiting,
        done: SaveDone,
    },
}

/// What a Save does while requests wait for the writer lock (ADR 0048).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::host) enum WhenWaiting {
    /// Refused, nothing saved ([`Host::save_document`](crate::host::Host::save_document), [`Host::save_as`](crate::host::Host::save_as)): a Save made now
    /// would leave out writes asked before it. Otherwise it is written
    /// before [`Host::submit`](crate::host::Host::submit) returns, without the queue.
    Refuse,
    /// Queued behind them, as `project.save` is, and also while its
    /// corrections need the lock another writer holds
    /// ([`Host::save_document_then`](crate::host::Host::save_document_then), [`Host::save_as_then`](crate::host::Host::save_as_then)).
    Queue,
}

impl Request {
    /// How it is ordered against the requests waiting for the lock: a
    /// client's message by its class; the layout's and the unsaved
    /// controls' writes as file writes;
    /// the window's Save and Save As as `project.save`.
    pub(super) fn order(&self) -> Order {
        match self {
            Request::Message { kind, message, .. } => class_of(kind, message).order,
            Request::Windows { .. } | Request::Unsaved { .. } => Order::Write,
            Request::Save { .. } => Order::Save,
        }
    }

    /// The request as it waits in the queue (`lock`: a client's message
    /// runs holding the writer lock).
    pub(super) fn into_job(self, lock: bool) -> Job {
        match self {
            Request::Message {
                client,
                id,
                text,
                kind,
                message,
                permit,
            } => Job::Message {
                client,
                id,
                text,
                kind,
                address: message
                    .get("address")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                lock,
                named: ["generation", "projectId"]
                    .iter()
                    .any(|key| message.get(*key).is_some_and(|v| !v.is_null())),
                permit,
            },
            Request::Windows { dir, edit, done } => Job::Windows { dir, edit, done },
            Request::Unsaved { done } => Job::Unsaved { done },
            Request::Save { save_as, done, .. } => Job::Save { save_as, done },
        }
    }
}
