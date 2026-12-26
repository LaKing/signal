use std::io::{self, ErrorKind, Read, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::sync_channel;
use std::time::{Duration, Instant};

use tungstenite::WebSocket;

use super::connection::{config, drain};
use super::{
    LARGE_INBOUND, MAX_MESSAGE, MAX_PATTERN_MESSAGE, Outbound, Permit, WRITE_STALL,
    is_pattern_write,
};

/// Large messages waiting hold at most LARGE_INBOUND, given back as
/// each is dropped; only a `pattern.write` may be large.
#[test]
fn large_messages_share_a_bounded_budget() {
    let held = Arc::new(AtomicUsize::new(0));
    let permits: Vec<Permit> = (0..4)
        .map(|_| Permit::take(&held, MAX_PATTERN_MESSAGE).unwrap())
        .collect();
    assert!(Permit::take(&held, MAX_MESSAGE + 1).is_none());
    drop(permits);
    assert_eq!(held.load(Ordering::SeqCst), 0);
    assert!(Permit::take(&held, LARGE_INBOUND).is_some());
    assert_eq!(held.load(Ordering::SeqCst), 0);
    assert!(is_pattern_write(
        r#"{"type": "pattern.write", "text": "x"}"#
    ));
    assert!(is_pattern_write(
        r#"{"text": "\"type\"", "type": "pattern.write"}"#
    ));
    assert!(!is_pattern_write(r#"{"type": "file.write", "text": "x"}"#));
    assert!(!is_pattern_write("not json"));
}
use std::sync::mpsc::TrySendError;
use tungstenite::protocol::Role;

/// A client socket that reads nothing and, unless `takes`, times out on
/// every write.
struct Socket {
    takes: bool,
    written: usize,
}

impl Read for Socket {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::from(ErrorKind::WouldBlock))
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.takes {
            self.written += buf.len();
            Ok(buf.len())
        } else {
            Err(io::Error::from(ErrorKind::TimedOut))
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn socket(takes: bool) -> WebSocket<Socket> {
    WebSocket::from_raw_socket(Socket { takes, written: 0 }, Role::Server, Some(config()))
}

/// auditor-1-unbounded-writer: frames keep arriving for a client whose
/// writes keep timing out. One message leaves the bounded queue, the rest
/// stay there (the control thread's `try_send` drops them), and the
/// client goes once its socket has taken nothing for the stall time.
#[test]
fn a_socket_that_takes_nothing_holds_one_message_and_is_dropped_after_the_stall() {
    let (queue, outgoing) = sync_channel(8);
    let mut ws = socket(false);
    let start = Instant::now();
    let mut stalled = None;
    let (mut sent, mut dropped) = (0usize, 0usize);
    for i in 0..10_000u64 {
        match queue.try_send(Outbound::Binary(vec![0; 1024])) {
            Ok(()) => sent += 1,
            Err(TrySendError::Full(_)) => dropped += 1,
            Err(TrySendError::Disconnected(_)) => panic!("the queue is gone"),
        }
        let now = start + Duration::from_micros(i * 150);
        assert!(
            drain(&mut ws, &outgoing, &mut stalled, now),
            "kept within the stall time"
        );
    }
    let mut left = 0;
    while outgoing.try_recv().is_ok() {
        left += 1;
    }
    assert_eq!(left, 8, "the queue stays full");
    assert_eq!(sent - left, 1, "one message taken into the WebSocket");
    assert_eq!(dropped, 10_000 - sent);
    assert_eq!(ws.get_ref().written, 0);
    let late = start + WRITE_STALL + Duration::from_millis(1);
    assert!(
        !drain(&mut ws, &outgoing, &mut stalled, late),
        "dropped after the stall"
    );
}

#[test]
fn a_socket_that_takes_everything_is_drained() {
    let (queue, outgoing) = sync_channel(8);
    let mut ws = socket(true);
    for _ in 0..8 {
        queue.try_send(Outbound::Text("{}".to_owned())).unwrap();
    }
    let mut stalled = None;
    assert!(drain(&mut ws, &outgoing, &mut stalled, Instant::now()));
    assert!(outgoing.try_recv().is_err());
    assert!(ws.get_ref().written >= 8 * 4);
    assert_eq!(stalled, None);
    drop(queue);
    assert!(
        !drain(&mut ws, &outgoing, &mut stalled, Instant::now()),
        "a dropped queue (an eviction) ends the client"
    );
}
