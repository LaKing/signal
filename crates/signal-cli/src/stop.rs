//! How `signal play` and `signal ui` are stopped: Enter, a closed stdin when
//! nothing else ends the run, and Ctrl-C.
//!
//! Ctrl-C used to end the process at once and with it everything recorded
//! (the audits of 2026-12-15): a session and a WAV are written when the run
//! ends. A signal handler needs `unsafe` (AGENTS.md rule 9), so while a run
//! plays from a terminal, the terminal hands Ctrl-C over as a key instead
//! (and Ctrl-\ and Ctrl-Z are keys too, which do nothing). It stops the run
//! as Enter does; a second one ends the process at once. A process that is
//! killed, or has no terminal, still writes nothing.

use std::io::{IsTerminal, Read};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustix::termios::{LocalModes, OptionalActions, Termios, tcgetattr, tcsetattr};

/// Ctrl-C as a key.
const CTRL_C: u8 = 0x03;
/// Ctrl-D as a key: a terminal's end of input.
const CTRL_D: u8 = 0x04;

/// The wait for the person's stop; dropped, the terminal is as it was.
pub struct Stopper {
    stop: Arc<AtomicBool>,
    terminal: Option<Termios>,
}

impl Stopper {
    /// Listens on stdin from now on. `ends`: something else ends the run
    /// (`--seconds`), so a closed stdin does not.
    pub fn listen(ends: bool) -> Stopper {
        let stop = Arc::new(AtomicBool::new(false));
        let terminal = keys_only();
        let (flag, before) = (Arc::clone(&stop), terminal.clone());
        std::thread::spawn(move || {
            for byte in std::io::stdin().lock().bytes() {
                match byte {
                    Ok(CTRL_C) if flag.load(Ordering::Relaxed) => {
                        restore(before.as_ref());
                        std::process::exit(130);
                    }
                    Ok(CTRL_C | CTRL_D | b'\n' | b'\r') => flag.store(true, Ordering::Relaxed),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            if !ends {
                flag.store(true, Ordering::Relaxed);
            }
        });
        Stopper { stop, terminal }
    }

    /// Whether the run was asked to stop.
    pub fn stopped(&self) -> &AtomicBool {
        &self.stop
    }
}

impl Drop for Stopper {
    fn drop(&mut self) {
        restore(self.terminal.as_ref());
    }
}

/// Makes a terminal on stdin give each key at once and Ctrl-C as one; its
/// settings before, to put back.
fn keys_only() -> Option<Termios> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        return None;
    }
    let before = tcgetattr(&stdin).ok()?;
    let mut keys = before.clone();
    keys.local_modes
        .remove(LocalModes::ICANON | LocalModes::ISIG);
    tcsetattr(&stdin, OptionalActions::Now, &keys).ok()?;
    Some(before)
}

fn restore(before: Option<&Termios>) {
    if let Some(before) = before {
        let _ = tcsetattr(std::io::stdin(), OptionalActions::Now, before);
    }
}
