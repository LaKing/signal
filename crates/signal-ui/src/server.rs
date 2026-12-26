//! The local servers (`docs/ui-protocol.md`): static files over HTTP
//! ([`crate::http`]: a fixed pool of workers with deadlines) and the protocol
//! over a WebSocket (`tungstenite`) on a second port, both on 127.0.0.1
//! unless remote clients are allowed explicitly.
//!
//! Each WebSocket client has its own thread, which authenticates it (the
//! first message must be `hello` with the session token) before the control
//! thread ever hears of it, then writes what the control thread queued for
//! it and reads its messages. The control thread only ever `try_send`s to a
//! client's bounded queue, and evicts a client by setting its flag and
//! dropping its sender: it never waits for a client thread.
//!
//! At most [`MAX_CLIENTS`] connections have a thread, a connection that has
//! not said `hello` yet included (M2.8-9). Such a connection keeps its place
//! for at most [`ADMISSION_DEADLINE`] from its acceptance, however it sends
//! its bytes: the deadline covers the whole handshake and `hello` (with the
//! token), not each read, and is checked between reads of at most
//! [`HANDSHAKE_POLL`], as is the stop. There is no separate budget for
//! connections before `hello`: whoever can open one can open as many as it
//! likes, so a smaller one would refuse a newcomer just as the full one
//! does; the deadline is what bounds how long any of them holds a place.
//!
//! A connection past [`MAX_CLIENTS`] waits in a bounded queue for one of
//! [`REFUSERS`] refusal threads, which completes its handshake, says
//! `too-many-clients` and closes it with code 1013 (try again later) and
//! that reason, all within [`REFUSAL_DEADLINE`]; a client that has not sent
//! its handshake by then is closed without one (a close reason needs a
//! WebSocket). While the queue is full, accepting waits: no
//! connection is dropped for want of a refusal thread. Every one of these
//! threads ends on its own; none is joined.

use crate::bindings::MAIN_PANEL;
use crate::http::{self, Files, HttpConnection};
use std::fs;
use std::io;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

mod accept;
mod connection;
#[cfg(test)]
mod tests;

use accept::{Accept, refusers};
pub(crate) use connection::Transport;

/// How long a connection has, from its acceptance, for its handshake and
/// `hello` with the token, however slowly it sends them.
const ADMISSION_DEADLINE: Duration = Duration::from_secs(5);

/// A read's timeout before `hello`: how often the deadline and the stop are
/// looked at.
const HANDSHAKE_POLL: Duration = Duration::from_millis(50);

/// A client thread's read timeout: how often it looks at its queue.
pub(crate) const CLIENT_POLL: Duration = Duration::from_millis(5);

/// A client whose socket takes nothing for this long is disconnected.
const WRITE_STALL: Duration = Duration::from_secs(2);

/// How long one write to a client's socket may wait, so its thread goes on
/// reading while the socket takes nothing.
const WRITE_POLL: Duration = Duration::from_millis(100);

/// The most a client's WebSocket holds unwritten: one message beyond what
/// the socket took (`drain`), and never more than this.
const MAX_WRITE_BUFFER: usize = 4 << 20;

/// The largest message a client may send (but a `pattern.write`); a larger
/// one closes the connection. Before `hello` every message is held to it.
pub(crate) const MAX_MESSAGE: usize = 64 << 10;

/// The largest `pattern.write` a client may send once it said `hello`
/// (external review, 2026-10-31): a pattern at the format's capacity,
/// 16,384 notes (`signal_project::pattern::MAX_NOTES`), as the editor writes
/// them (at most about 110 bytes each, JSON-escaped), with room to spare.
/// A larger message, or a message over [`MAX_MESSAGE`] that is not a
/// `pattern.write`, closes the connection.
pub(crate) const MAX_PATTERN_MESSAGE: usize = 4 << 20;

/// The bytes of messages over [`MAX_MESSAGE`] from all clients that the
/// host holds at once, from the client thread's read until the message has
/// been handled: in the inbound queue, or waiting behind the writer lock as
/// a queued job (the job keeps its [`Permit`]). Each client has at most one
/// of them held ([`Permit`]'s `own`); a client thread with another waits
/// (reading nothing more from its client, still writing to it) until there
/// is room. So large messages take at most this much in the host, plus,
/// per client, the one its thread has read and holds while it waits:
/// [`MAX_CLIENTS`] × [`MAX_PATTERN_MESSAGE`] (the WebSocket's own limit
/// bounds what it reads).
const LARGE_INBOUND: usize = 4 * MAX_PATTERN_MESSAGE;

/// Messages from all clients waiting for the control thread.
const INBOUND: usize = 1024;

/// WebSocket connections with a thread, those before `hello` included.
pub const MAX_CLIENTS: usize = 32;

/// Threads that refuse the connections past [`MAX_CLIENTS`].
pub(crate) const REFUSERS: usize = 2;

/// Connections waiting for a refusal thread.
pub(crate) const REFUSAL_QUEUE: usize = 16;

/// How long a refusal may take: the handshake, the reason, the close.
pub(crate) const REFUSAL_DEADLINE: Duration = Duration::from_secs(1);

/// What the servers need.
#[derive(Clone, Debug)]
pub struct ServerOptions {
    /// The HTTP port; 0 for a free one. The WebSocket takes a free port.
    pub port: u16,
    /// Bind every interface (remote clients) instead of 127.0.0.1. Off by
    /// default; the token is then sent in clear text over the network.
    pub remote: bool,
    /// The UI library: the repository's `ui/` folder.
    pub ui_dir: PathBuf,
    /// The project's own `ui/` folder (its panels and `assets/`).
    pub project_ui: PathBuf,
    /// Each client's queue of outgoing messages.
    pub client_queue: usize,
}

/// What a client's token lets it do (ADR 0053).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The session token: Signal's own pages, `signal mcp`, the CLI.
    App,
    /// A project's panel token: a page served from a project (its
    /// `ui/main.html` in a panel window, `signal ui`'s panel URL) acts only
    /// on that project, named by its identity ([`PanelTokens`]).
    Project(PathBuf),
}

/// The panel token (ADR 0053): one per project identity, made anew
/// whenever another project is open, so a token handed to a project's panel
/// admits nothing once its project is closed. Shared by the servers (which
/// admit it), the host (which makes it) and the app's windows (which hand it
/// to panel windows).
#[derive(Clone, Default)]
pub struct PanelTokens(Arc<Mutex<Option<(PathBuf, String)>>>);

impl std::fmt::Debug for PanelTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PanelTokens(…)")
    }
}

impl PanelTokens {
    /// The current project's panel token (none before a project's identity
    /// is known, or when the system's random source failed).
    pub fn token(&self) -> Option<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|(_, token)| token.clone())
    }

    /// A new token for `identity` unless the current one is for it; true
    /// when it changed (every client of the old one must go).
    pub(crate) fn serve(&self, identity: &std::path::Path) -> bool {
        let mut current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if current.as_ref().is_some_and(|(id, _)| id == identity) {
            return false;
        }
        *current = token().ok().map(|token| (identity.to_owned(), token));
        true
    }

    /// The identity `token` is the panel token of, compared in constant time.
    fn admits(&self, token: &str) -> Option<PathBuf> {
        let current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        current
            .as_ref()
            .filter(|(_, own)| same(token, own))
            .map(|(identity, _)| identity.clone())
    }
}

/// What a client thread tells the control thread.
pub(crate) enum Inbound {
    /// A client said `hello` with a token: the session's or a panel's.
    Connected {
        client: u64,
        queue: SyncSender<Outbound>,
        evicted: Arc<AtomicBool>,
        gate: Arc<AtomicBool>,
        scope: Scope,
    },
    /// A text message from a connected client; one over [`MAX_MESSAGE`]
    /// holds its share of [`LARGE_INBOUND`] until it is dropped.
    Text {
        client: u64,
        text: String,
        permit: Option<Permit>,
    },
    /// The client is gone.
    Gone { client: u64 },
}

/// A large message's share of [`LARGE_INBOUND`], given back when dropped
/// (the control thread has handled the message, at once or as a job queued
/// behind the writer lock).
pub(crate) struct Permit {
    held: Arc<AtomicUsize>,
    bytes: usize,
    /// Its client's flag: one large message held per client.
    own: Option<Arc<AtomicBool>>,
}

impl Permit {
    /// [`Permit::take`] for a client whose `own` flag says it holds none.
    fn take_own(held: &Arc<AtomicUsize>, own: &Arc<AtomicBool>, bytes: usize) -> Option<Permit> {
        if own.swap(true, Ordering::SeqCst) {
            return None;
        }
        match Permit::take(held, bytes) {
            Some(mut permit) => {
                permit.own = Some(Arc::clone(own));
                Some(permit)
            }
            None => {
                own.store(false, Ordering::SeqCst);
                None
            }
        }
    }

    /// `bytes` of `held`, when they fit in [`LARGE_INBOUND`].
    fn take(held: &Arc<AtomicUsize>, bytes: usize) -> Option<Permit> {
        held.try_update(Ordering::SeqCst, Ordering::SeqCst, |now| {
            (now + bytes <= LARGE_INBOUND).then_some(now + bytes)
        })
        .ok()
        .map(|_| Permit {
            held: Arc::clone(held),
            bytes,
            own: None,
        })
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.held.fetch_sub(self.bytes, Ordering::SeqCst);
        if let Some(own) = &self.own {
            own.store(false, Ordering::SeqCst);
        }
    }
}

/// Test hooks: the whole large-message budget held ([`Server::hold_large`]).
#[cfg(feature = "test-hooks")]
pub(crate) struct LargeHold(#[allow(dead_code)] Permit);

/// Whether a client's message is a `pattern.write` (only its `type` is read).
fn is_pattern_write(text: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Kind<'a> {
        #[serde(rename = "type", borrow)]
        kind: std::borrow::Cow<'a, str>,
    }
    serde_json::from_str::<Kind>(text).is_ok_and(|k| k.kind == "pattern.write")
}

/// A message to a client.
pub(crate) enum Outbound {
    Text(String),
    Binary(Vec<u8>),
}

/// The running servers; dropping them stops the HTTP workers and the accept
/// threads, each within a few polls whatever the clients do.
pub(crate) struct Server {
    http: SocketAddr,
    ws: SocketAddr,
    token: String,
    /// The current project's panel token (ADR 0053).
    pub(crate) panel: PanelTokens,
    pub(crate) inbound: Receiver<Inbound>,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    /// The project's `ui/` folder served under `/project/` (Signal.app opens
    /// another project while running: [`Server::set_project_ui`]).
    project: Arc<RwLock<PathBuf>>,
    /// How a client's connection is made (shared with the accept thread).
    #[cfg_attr(not(feature = "in-process"), allow(dead_code))]
    accept: Arc<Accept>,
    /// The HTTP workers' queue (test hooks: in-process HTTP clients).
    #[cfg_attr(not(feature = "in-process"), allow(dead_code))]
    http_queue: SyncSender<HttpConnection>,
}

impl Server {
    pub(crate) fn start(options: &ServerOptions) -> io::Result<Server> {
        let ip = if options.remote {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else {
            IpAddr::V4(Ipv4Addr::LOCALHOST)
        };
        let token = token()?;
        let panel = PanelTokens::default();
        let stop = Arc::new(AtomicBool::new(false));
        let http = TcpListener::bind(SocketAddr::new(ip, options.port))?;
        let http_addr = http.local_addr()?;
        let listener = TcpListener::bind(SocketAddr::new(ip, 0))?;
        listener.set_nonblocking(true)?;
        let ws_addr = listener.local_addr()?;
        let (inbound_tx, inbound) = sync_channel(INBOUND);

        let project = Arc::new(RwLock::new(options.project_ui.clone()));
        let files = Files {
            ui: options.ui_dir.clone(),
            project: Arc::clone(&project),
            port: http_addr.port(),
            ws_port: ws_addr.port(),
            remote: options.remote,
        };
        let (http_queue, mut threads) = http::workers(files, &stop)?;
        threads.push(http::accept(http, http_queue.clone(), Arc::clone(&stop))?);

        let accept = Arc::new(Accept {
            token: token.clone(),
            panel: panel.clone(),
            inbound: inbound_tx,
            queue: options.client_queue.max(1),
            http_port: http_addr.port(),
            remote: options.remote,
            stop: Arc::clone(&stop),
            next: Arc::new(AtomicU64::new(1)),
            clients: Arc::new(AtomicUsize::new(0)),
            large: Arc::new(AtomicUsize::new(0)),
            admission: AtomicU64::new(micros(ADMISSION_DEADLINE)),
            refusals: refusers(http_addr.port(), options.remote, &stop)?,
        });
        let accepting = Arc::clone(&accept);
        threads.push(
            thread::Builder::new()
                .name("signal-ui-accept".to_owned())
                .spawn(move || accepting.run(&listener))?,
        );
        Ok(Server {
            http: http_addr,
            ws: ws_addr,
            token,
            panel,
            inbound,
            stop,
            threads,
            project,
            accept,
            http_queue,
        })
    }

    /// Test hooks: the servers without a socket. Nothing is bound; clients
    /// connect through [`connect_local`](Server::connect_local), HTTP clients
    /// through [`LocalConnector::connect_http`], and are served by the same
    /// connection code and HTTP workers as over TCP.
    #[cfg(feature = "in-process")]
    pub(crate) fn start_local(options: &ServerOptions) -> io::Result<Server> {
        let token = token()?;
        let panel = PanelTokens::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (inbound_tx, inbound) = sync_channel(INBOUND);
        let none = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
        let project = Arc::new(RwLock::new(options.project_ui.clone()));
        // Port 0: in-process HTTP clients send `Host: 127.0.0.1:0`.
        let files = Files {
            ui: options.ui_dir.clone(),
            project: Arc::clone(&project),
            port: 0,
            ws_port: 0,
            remote: false,
        };
        let (http_queue, threads) = http::workers(files, &stop)?;
        let accept = Arc::new(Accept {
            token: token.clone(),
            panel: panel.clone(),
            inbound: inbound_tx,
            queue: options.client_queue.max(1),
            http_port: 0,
            remote: false,
            stop: Arc::clone(&stop),
            next: Arc::new(AtomicU64::new(1)),
            clients: Arc::new(AtomicUsize::new(0)),
            large: Arc::new(AtomicUsize::new(0)),
            admission: AtomicU64::new(micros(ADMISSION_DEADLINE)),
            refusals: refusers(0, false, &stop)?,
        });
        Ok(Server {
            http: none,
            ws: none,
            token,
            panel,
            inbound,
            stop,
            threads,
            project,
            accept,
            http_queue,
        })
    }

    /// In process (`in-process`): a client's end of an in-process connection, served by a
    /// client thread exactly as an accepted TCP connection is.
    #[cfg(feature = "in-process")]
    pub(crate) fn connect_local(&self) -> crate::local::LocalStream {
        self.local_connector().connect()
    }

    /// In process (`in-process`): what makes in-process connections, for another thread
    /// than the one that owns the servers.
    #[cfg(feature = "in-process")]
    pub(crate) fn local_connector(&self) -> LocalConnector {
        LocalConnector {
            accept: Arc::clone(&self.accept),
            http: self.http_queue.clone(),
        }
    }

    /// Test hooks: the admission deadline of connections accepted from now
    /// on ([`ADMISSION_DEADLINE`] by default).
    #[cfg(feature = "test-hooks")]
    pub(crate) fn set_admission_deadline(&self, deadline: Duration) {
        self.accept
            .admission
            .store(micros(deadline), Ordering::Relaxed);
    }

    /// Test hooks: the bytes of large messages the host holds now
    /// ([`LARGE_INBOUND`]).
    #[cfg(feature = "test-hooks")]
    pub(crate) fn large_held(&self) -> usize {
        self.accept.large.load(Ordering::SeqCst)
    }

    /// Test hooks: holds the whole large-message budget until the hold is
    /// dropped, so a large message waits for room; None when some is held.
    #[cfg(feature = "test-hooks")]
    pub(crate) fn hold_large(&self) -> Option<LargeHold> {
        Permit::take(&self.accept.large, LARGE_INBOUND).map(LargeHold)
    }

    /// Serves `dir` (a project's `ui/` folder) under `/project/` from now on.
    pub(crate) fn set_project_ui(&self, dir: PathBuf) {
        *self.project.write().unwrap_or_else(PoisonError::into_inner) = dir;
    }

    pub(crate) fn http_addr(&self) -> SocketAddr {
        self.http
    }

    pub(crate) fn ws_addr(&self) -> SocketAddr {
        self.ws
    }

    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    /// The URL to open: the page, with the WebSocket's port and the token
    /// in the fragment (never sent over HTTP, so in no request or log).
    pub(crate) fn url(&self) -> String {
        self.url_of("/")
    }

    /// The project's main panel (`ui/main.html`, else the generated one),
    /// with the WebSocket's port and the project's panel token (ADR 0053:
    /// project content never holds the session token), or no token before
    /// one is made.
    pub(crate) fn panel_url(&self) -> String {
        let path = format!("/project/{MAIN_PANEL}");
        match self.panel.token() {
            Some(token) => self.url_with(&path, &token),
            None => format!(
                "http://127.0.0.1:{}{path}#ws={}",
                self.http.port(),
                self.ws.port()
            ),
        }
    }

    /// The page at `path` (from `/`), with the same fragment.
    pub(crate) fn url_of(&self, path: &str) -> String {
        self.url_with(path, &self.token)
    }

    fn url_with(&self, path: &str, token: &str) -> String {
        format!(
            "http://127.0.0.1:{}{path}#ws={}&token={token}",
            self.http.port(),
            self.ws.port(),
        )
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// A random session token: 32 bytes of the system's random source, as hex.
fn token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn micros(duration: Duration) -> u64 {
    u64::try_from(duration.as_micros()).unwrap_or(u64::MAX)
}

/// Equal in time independent of where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// `host:port` (with `[…]` for IPv6) as host and port.
pub(crate) fn host_port(text: &str) -> Option<(&str, u16)> {
    let (host, port) = text.rsplit_once(':')?;
    Some((host, port.parse().ok()?))
}

pub(crate) fn loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

/// In process (`in-process`, `signal mcp` and the tests): makes in-process connections to a server (from any thread),
/// served by a client thread exactly as an accepted TCP connection is.
#[cfg(feature = "in-process")]
#[derive(Clone)]
pub struct LocalConnector {
    accept: Arc<Accept>,
    http: SyncSender<HttpConnection>,
}

#[cfg(feature = "in-process")]
impl LocalConnector {
    /// A new client's end of an in-process connection.
    pub fn connect(&self) -> crate::local::LocalStream {
        let (client, server) = crate::local::pair();
        self.accept.spawn(server);
        client
    }

    /// A new HTTP client's end of an in-process connection, served by the
    /// HTTP workers exactly as an accepted TCP connection is (closed at once
    /// when their queue is full). It must send `Host: 127.0.0.1:0`.
    pub fn connect_http(&self) -> crate::local::LocalStream {
        let (client, server) = crate::local::pair();
        let _ = self.http.try_send(Box::new(server));
        client
    }
}

/// A browser's `Origin` must be the HTTP server's own: a loopback name and
/// the HTTP port; with remote clients, the host this request was sent to
/// (its `Host`) and the HTTP port. A client without `Origin` is not a
/// browser page and is let through to the token check.
pub(crate) fn origin_allowed(
    origin: Option<&str>,
    host: Option<&str>,
    http_port: u16,
    remote: bool,
) -> bool {
    let Some(origin) = origin else {
        return true;
    };
    let Some((origin_host, origin_port)) = origin.strip_prefix("http://").and_then(host_port)
    else {
        return false;
    };
    if origin_port != http_port {
        return false;
    }
    if remote {
        host.and_then(host_port)
            .is_some_and(|(host, _)| host == origin_host)
    } else {
        loopback(origin_host)
    }
}
