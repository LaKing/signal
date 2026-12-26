//! One client's connection: its handshake, then its messages both ways.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::protocol::frame::CloseFrame;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{Error as WsError, Message, WebSocket};

use super::accept::Deadline;
use super::{
    CLIENT_POLL, HANDSHAKE_POLL, Inbound, MAX_MESSAGE, MAX_PATTERN_MESSAGE, MAX_WRITE_BUFFER,
    Outbound, PanelTokens, Permit, Scope, WRITE_POLL, WRITE_STALL, is_pattern_write,
    origin_allowed, same,
};
use crate::PROTOCOL;

/// A client connection's byte stream: TCP, or (test hooks) in-process.
pub(crate) trait Transport: Read + Write + Send + 'static {
    /// How long a read waits.
    fn read_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    /// How long a write waits.
    fn write_timeout(&self, timeout: Option<Duration>) -> io::Result<()>;
    /// An HTTP response is complete: the client reads to its end.
    fn finish(&self) {}
}

impl Transport for TcpStream {
    fn read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.set_read_timeout(timeout)
    }
    fn write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.set_write_timeout(timeout)
    }
    fn finish(&self) {
        let _ = self.shutdown(Shutdown::Write);
    }
}

/// One client's thread.
pub(super) struct Connection {
    pub(super) client: u64,
    pub(super) token: String,
    pub(super) panel: PanelTokens,
    pub(super) inbound: SyncSender<Inbound>,
    pub(super) large: Arc<AtomicUsize>,
    /// Whether this client holds a large message ([`Permit`]).
    pub(super) own: Arc<AtomicBool>,
    pub(super) queue: usize,
    pub(super) http_port: u16,
    pub(super) remote: bool,
    pub(super) stop: Arc<AtomicBool>,
}

/// An error message as the protocol sends it.
pub(super) fn error_text(code: &str, message: &str) -> String {
    json!({"type": "error", "code": code, "message": message}).to_string()
}

impl Connection {
    /// Serves a connection admitted with a place, which must have said
    /// `hello` with the token by `until` ([`ADMISSION_DEADLINE`](crate::server::ADMISSION_DEADLINE)).
    pub(super) fn run<S: Transport>(self, stream: S, until: Instant) {
        if stream.read_timeout(Some(HANDSHAKE_POLL)).is_err()
            || stream.write_timeout(Some(WRITE_POLL)).is_err()
        {
            return;
        }
        let stream = Deadline {
            stream,
            until: Some(until),
            stop: Arc::clone(&self.stop),
        };
        let Some(mut ws) = handshake(stream, self.http_port, self.remote) else {
            return;
        };
        let hello = self.hello(&mut ws);
        // Said or not, `hello` is over: the refusal below has its own bound,
        // and the client's reads from now on are the polls of `serve`.
        ws.get_mut().until = None;
        let scope = match hello {
            Ok(scope) => scope,
            Err(refused) => return Self::refuse(ws, refused),
        };
        if ws.get_mut().stream.read_timeout(Some(CLIENT_POLL)).is_err() {
            return;
        }
        // Said `hello`: a `pattern.write` may be larger (checked in `serve`).
        ws.set_config(|c| {
            c.max_message_size = Some(MAX_PATTERN_MESSAGE);
            c.max_frame_size = Some(MAX_PATTERN_MESSAGE);
        });
        let (queue, outgoing) = sync_channel(self.queue);
        let evicted = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(AtomicBool::new(false));
        let connected = Inbound::Connected {
            client: self.client,
            queue,
            evicted: Arc::clone(&evicted),
            gate: Arc::clone(&gate),
            scope,
        };
        if self.inbound.send(connected).is_ok() {
            self.serve(&mut ws, &outgoing, &evicted, &gate);
        }
        let _ = ws.close(None);
        let _ = ws.flush();
        let _ = self.inbound.send(Inbound::Gone {
            client: self.client,
        });
    }

    /// A refused `hello`: its error, then the close with its code.
    pub(super) fn refuse<S: Read + Write>(
        mut ws: WebSocket<S>,
        (code, close, message): (&'static str, CloseCode, String),
    ) {
        let _ = ws.send(Message::text(error_text(code, &message)));
        let _ = ws.close(Some(CloseFrame {
            code: close,
            reason: code.to_owned().into(),
        }));
        // Let the close go out.
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until && ws.flush().is_err() {}
    }

    /// The first message: `hello` with the protocol version and a token,
    /// the session's ([`Scope::App`]) or the current project's panel token
    /// ([`Scope::Project`], ADR 0053).
    fn hello<S: Read + Write>(
        &self,
        ws: &mut WebSocket<S>,
    ) -> Result<Scope, (&'static str, CloseCode, String)> {
        let unauthorized = |message: &str| ("unauthorized", CloseCode::Policy, message.to_owned());
        let text = match ws.read() {
            Ok(Message::Text(text)) => text.to_string(),
            Ok(_) => return Err(unauthorized("the first message must be hello")),
            Err(_) => return Err(unauthorized("no hello")),
        };
        let hello: Value = serde_json::from_str(&text).map_err(|_| unauthorized("not JSON"))?;
        if hello.get("type").and_then(Value::as_str) != Some("hello") {
            return Err(unauthorized("the first message must be hello"));
        }
        let token = hello.get("token").and_then(Value::as_str).unwrap_or("");
        let scope = if same(token, &self.token) {
            Scope::App
        } else if let Some(identity) = self.panel.admits(token) {
            Scope::Project(identity)
        } else {
            return Err(unauthorized("bad token"));
        };
        if hello.get("protocol").and_then(Value::as_u64) != Some(u64::from(PROTOCOL)) {
            return Err((
                "protocol",
                CloseCode::Protocol,
                format!("this server speaks protocol {PROTOCOL}"),
            ));
        }
        Ok(scope)
    }

    pub(super) fn serve<S: Read + Write>(
        &self,
        ws: &mut WebSocket<S>,
        outgoing: &Receiver<Outbound>,
        evicted: &AtomicBool,
        gate: &AtomicBool,
    ) {
        let mut stalled: Option<Instant> = None;
        loop {
            if self.stop.load(Ordering::Relaxed) || evicted.load(Ordering::Relaxed) {
                return;
            }
            // The writer gate (test hooks): hold the queue unwritten.
            if !gate.load(Ordering::Relaxed) && !drain(ws, outgoing, &mut stalled, Instant::now()) {
                return;
            }
            match ws.read() {
                Ok(Message::Text(text)) => {
                    let permit = if text.len() > MAX_MESSAGE {
                        if !is_pattern_write(&text) {
                            return;
                        }
                        match self.room(ws, outgoing, &mut stalled, evicted, gate, text.len()) {
                            Some(permit) => Some(permit),
                            None => return,
                        }
                    } else {
                        None
                    };
                    let message = Inbound::Text {
                        client: self.client,
                        text: text.to_string(),
                        permit,
                    };
                    if self.inbound.send(message).is_err() {
                        return;
                    }
                }
                Ok(Message::Close(_)) => return,
                Ok(_) => {}
                Err(WsError::Io(e)) if would_block(&e) => {}
                Err(_) => return,
            }
        }
    }
}

impl Connection {
    /// Waits for room for a large message of `bytes` ([`LARGE_INBOUND`](crate::server::LARGE_INBOUND)),
    /// writing what is queued for the client meanwhile; None when the
    /// client is to go (stop, eviction, a stalled socket).
    fn room<S: Read + Write>(
        &self,
        ws: &mut WebSocket<S>,
        outgoing: &Receiver<Outbound>,
        stalled: &mut Option<Instant>,
        evicted: &AtomicBool,
        gate: &AtomicBool,
        bytes: usize,
    ) -> Option<Permit> {
        loop {
            if let Some(permit) = Permit::take_own(&self.large, &self.own, bytes) {
                return Some(permit);
            }
            if self.stop.load(Ordering::Relaxed) || evicted.load(Ordering::Relaxed) {
                return None;
            }
            if !gate.load(Ordering::Relaxed) && !drain(ws, outgoing, stalled, Instant::now()) {
                return None;
            }
            thread::sleep(CLIENT_POLL);
        }
    }
}

/// The WebSocket handshake, refused (403) for a page of another origin.
pub(super) fn handshake<S: Read + Write>(
    stream: S,
    http_port: u16,
    remote: bool,
) -> Option<WebSocket<S>> {
    // The refusal's type is tungstenite's handshake callback's.
    #[allow(clippy::result_large_err)]
    let check = move |request: &Request, response: Response| {
        let header = |name: &str| {
            request
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        if origin_allowed(
            header("origin").as_deref(),
            header("host").as_deref(),
            http_port,
            remote,
        ) {
            Ok(response)
        } else {
            let mut refusal = ErrorResponse::new(Some("origin not allowed".to_owned()));
            *refusal.status_mut() = tungstenite::http::StatusCode::FORBIDDEN;
            Err(refusal)
        }
    };
    tungstenite::accept_hdr_with_config(stream, check, Some(config())).ok()
}

/// The WebSocket configuration: messages from a client up to
/// [`MAX_MESSAGE`], and at most [`MAX_WRITE_BUFFER`] held unwritten.
pub(super) fn config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE))
        .max_write_buffer_size(MAX_WRITE_BUFFER)
}

/// Writes what is queued for a client while its socket takes it: a message,
/// then a flush, so the WebSocket holds at most one message beyond what the
/// socket took. A flush the socket does not take stops the drain: the rest
/// stays in the bounded queue, where the control thread drops data frames
/// and evicts for a reply. Whether to keep the client: not once its socket
/// has taken nothing for [`WRITE_STALL`] (as of `now`), nor after an error
/// or once its queue is dropped (an eviction). A single message larger than
/// [`MAX_WRITE_BUFFER`] (a large project's `graph`) is taken when nothing is
/// unwritten, which the flush before it guarantees; the limit is restored
/// once the socket took it, so a backlog stays bounded.
pub(super) fn drain<S: Read + Write>(
    ws: &mut WebSocket<S>,
    outgoing: &Receiver<Outbound>,
    stalled: &mut Option<Instant>,
    now: Instant,
) -> bool {
    loop {
        match ws.flush() {
            Ok(()) => {
                *stalled = None;
                if ws.get_config().max_write_buffer_size != MAX_WRITE_BUFFER {
                    ws.set_config(|c| c.max_write_buffer_size = MAX_WRITE_BUFFER);
                }
            }
            Err(WsError::Io(e)) if would_block(&e) => {
                let since = *stalled.get_or_insert(now);
                return now.duration_since(since) <= WRITE_STALL;
            }
            Err(_) => return false,
        }
        let message = match outgoing.try_recv() {
            Ok(Outbound::Text(text)) => Message::text(text),
            Ok(Outbound::Binary(bytes)) => Message::binary(bytes),
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Disconnected) => return false,
        };
        if message.len() >= MAX_WRITE_BUFFER {
            let size = message.len() + MAX_WRITE_BUFFER;
            ws.set_config(|c| c.max_write_buffer_size = size);
        }
        match ws.write(message) {
            // Buffered; the next flush says whether the socket took it.
            Ok(()) => {}
            Err(WsError::Io(e)) if would_block(&e) => {}
            Err(_) => return false,
        }
    }
}

pub(super) fn would_block(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}
