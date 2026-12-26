//! Clients accepted, one place each, and refused beyond them.

use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tungstenite::Message;
use tungstenite::protocol::frame::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;

use super::connection::{Connection, Transport, error_text, handshake, would_block};
use super::{
    HANDSHAKE_POLL, Inbound, MAX_CLIENTS, PanelTokens, REFUSAL_DEADLINE, REFUSAL_QUEUE, REFUSERS,
};

/// The WebSocket's accept loop.
pub(super) struct Accept {
    pub(super) token: String,
    pub(super) panel: PanelTokens,
    pub(super) inbound: SyncSender<Inbound>,
    pub(super) queue: usize,
    pub(super) http_port: u16,
    pub(super) remote: bool,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) next: Arc<AtomicU64>,
    /// Connections with a thread ([`MAX_CLIENTS`]).
    pub(super) clients: Arc<AtomicUsize>,
    /// The bytes of large messages waiting ([`LARGE_INBOUND`](crate::server::LARGE_INBOUND)).
    pub(super) large: Arc<AtomicUsize>,
    /// The admission deadline in microseconds ([`ADMISSION_DEADLINE`](crate::server::ADMISSION_DEADLINE)).
    pub(super) admission: AtomicU64,
    /// Connections past the limit, for the refusal threads.
    pub(super) refusals: SyncSender<Box<dyn Transport>>,
}

/// A connection's place among the [`MAX_CLIENTS`], given back when its
/// thread ends (or is never started).
pub(super) struct Place(pub(super) Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Starts the [`REFUSERS`] refusal threads (detached; each ends on stop or
/// when the servers are gone) and returns their queue.
pub(super) fn refusers(
    http_port: u16,
    remote: bool,
    stop: &Arc<AtomicBool>,
) -> io::Result<SyncSender<Box<dyn Transport>>> {
    let (refusals, waiting) = sync_channel::<Box<dyn Transport>>(REFUSAL_QUEUE);
    let waiting = Arc::new(Mutex::new(waiting));
    for k in 0..REFUSERS {
        let waiting = Arc::clone(&waiting);
        let stop = Arc::clone(stop);
        thread::Builder::new()
            .name(format!("signal-ui-refuse-{k}"))
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let next = waiting
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .recv_timeout(Duration::from_millis(10));
                    match next {
                        Ok(stream) => refuse(stream, http_port, remote, &stop),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
            })?;
    }
    Ok(refusals)
}

/// A stream with an absolute deadline: until it is lifted (`until: None`),
/// a read or write that times out is tried again, and every one fails once
/// `until` has passed or the servers stop. So a client sending its handshake
/// a byte at a time holds its thread (a refusal's or its own, before
/// `hello`) no longer than the deadline, whatever the stream's own timeouts.
pub(super) struct Deadline<S> {
    pub(super) stream: S,
    pub(super) until: Option<Instant>,
    pub(super) stop: Arc<AtomicBool>,
}

impl<S: Read + Write> Deadline<S> {
    fn within<T>(&mut self, mut io: impl FnMut(&mut S) -> io::Result<T>) -> io::Result<T> {
        let Some(until) = self.until else {
            return io(&mut self.stream);
        };
        loop {
            if Instant::now() >= until || self.stop.load(Ordering::Relaxed) {
                return Err(io::Error::from(ErrorKind::TimedOut));
            }
            match io(&mut self.stream) {
                Err(e) if would_block(&e) || e.kind() == ErrorKind::Interrupted => {}
                other => return other,
            }
        }
    }
}

impl<S: Read + Write> Read for Deadline<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.within(|s| s.read(buf))
    }
}

impl<S: Read + Write> Write for Deadline<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.within(|s| s.write(buf))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.within(|s| s.flush())
    }
}

/// Refuses a connection past [`MAX_CLIENTS`]: its handshake (the Origin
/// rule as for any client), the `too-many-clients` error, and a close with
/// code 1013 and that reason, within [`REFUSAL_DEADLINE`].
pub(super) fn refuse(
    stream: Box<dyn Transport>,
    http_port: u16,
    remote: bool,
    stop: &Arc<AtomicBool>,
) {
    let poll = Some(HANDSHAKE_POLL);
    if stream.read_timeout(poll).is_err() || stream.write_timeout(poll).is_err() {
        return;
    }
    let stream = Deadline {
        stream,
        until: Some(Instant::now() + REFUSAL_DEADLINE),
        stop: Arc::clone(stop),
    };
    let Some(mut ws) = handshake(stream, http_port, remote) else {
        return;
    };
    let message = format!("at most {MAX_CLIENTS} clients are connected; try again later");
    let _ = ws.send(Message::text(error_text("too-many-clients", &message)));
    let _ = ws.close(Some(CloseFrame {
        code: CloseCode::Again,
        reason: "too-many-clients".into(),
    }));
    // Let the close go out: the stream waits for it up to the deadline.
    let _ = ws.flush();
    ws.get_mut().stream.finish();
}

impl Accept {
    pub(super) fn run(&self, listener: &TcpListener) {
        while !self.stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((stream, _)) => {
                    if stream.set_nonblocking(false).is_ok() {
                        self.spawn(stream);
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    /// A client thread for an accepted connection, while fewer than
    /// [`MAX_CLIENTS`] have one; else it goes to the refusal threads,
    /// waiting (until stop) while their queue is full.
    pub(super) fn spawn<S: Transport>(&self, stream: S) {
        let admitted = self
            .clients
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < MAX_CLIENTS).then_some(n + 1)
            })
            .is_ok();
        if !admitted {
            let mut stream: Box<dyn Transport> = Box::new(stream);
            loop {
                match self.refusals.try_send(stream) {
                    Ok(()) | Err(TrySendError::Disconnected(_)) => return,
                    Err(TrySendError::Full(back)) => {
                        if self.stop.load(Ordering::Relaxed) {
                            return;
                        }
                        stream = back;
                        thread::sleep(Duration::from_millis(10));
                    }
                }
            }
        }
        let place = Place(Arc::clone(&self.clients));
        let admission = Duration::from_micros(self.admission.load(Ordering::Relaxed));
        let until = Instant::now() + admission;
        let client = self.next.fetch_add(1, Ordering::Relaxed);
        let connection = Connection {
            client,
            token: self.token.clone(),
            panel: self.panel.clone(),
            inbound: self.inbound.clone(),
            large: Arc::clone(&self.large),
            own: Arc::new(AtomicBool::new(false)),
            queue: self.queue,
            http_port: self.http_port,
            remote: self.remote,
            stop: Arc::clone(&self.stop),
        };
        // Detached: it ends on its own (stop, eviction, a closed or stalled
        // socket), and gives its place back (as does a thread not started).
        let _ = thread::Builder::new()
            .name(format!("signal-ui-client-{client}"))
            .spawn(move || {
                let _place = place;
                connection.run(stream, until);
            });
    }
}
