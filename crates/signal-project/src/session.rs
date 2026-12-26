//! Session directories (`docs/session-format.md`): the initial project, every
//! plan version swapped in, and every command with its effective frame, as
//! text. [`SessionRecorder`] writes one; [`LiveRecorder`] feeds it from a
//! real-time [`Controller`](signal_output::Controller), with the outcome of
//! every latent module's due block (M2.7-4); [`Session::load`] reads and
//! validates one; [`replay`] renders it offline through the same engine API a
//! live driver uses (ADR 0006, V10), exactly as it was played, and
//! [`replay_with`] can render it ideally instead. Control-thread code: it
//! allocates and does I/O.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use signal_core::fnv1a64;
use signal_engine::Provenance;

use crate::session_inputs::InputToml;
use crate::{Diagnostic, Severity, SourceFile};

pub use crate::session_inputs::{
    INPUTS_DIR, InputDevice, InputHistory, SessionInput, input_file, plan_sources, slot_name,
    sources_of,
};

mod boundaries;
mod edits;
mod live;
mod load;
mod recorder;
mod replay;
mod state;

use boundaries::BoundariesToml;
pub use boundaries::{Boundaries, BoundaryKind, BoundaryRecord, Device, Here, Machine};
pub use edits::{Command, Edit, EditKind};
pub use live::{LiveRecorder, REFUSED_KEPT};
pub use load::Session;
pub use recorder::{PendingEdit, SessionRecorder};
pub use replay::{BoundaryReplay, Replay, ReplayError, ReplayOptions, replay, replay_with};
pub use state::sink_of;

/// The session format version this build reads and writes.
pub const FORMAT_VERSION: i64 = 1;

/// The session file in a session directory.
pub const SESSION_FILE: &str = "session.toml";

/// The command log in a session directory.
pub const EDITS_FILE: &str = "edits.jsonl";

/// The folder of plan versions (`projects/v<N>/`) in a session directory.
pub const PROJECTS_DIR: &str = "projects";

/// The boundary records in a session directory (M2.7-4).
pub const BOUNDARIES_FILE: &str = "boundaries.jsonl";

/// The delivered results of the boundary records, when recorded (M2.7-4).
pub const BOUNDARY_DATA_FILE: &str = "boundary-data.f32";

/// `session.toml` as written.
#[derive(Serialize)]
struct SessionOut<'a> {
    format_version: i64,
    sample_rate: u32,
    seed: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    frames: Option<u64>,
    conversion: &'static str,
    library_version: &'static str,
    provenance: &'a Provenance,
    machine: &'a Machine,
    #[serde(skip_serializing_if = "Option::is_none")]
    boundaries: Option<BoundariesToml>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    inputs: Vec<InputToml>,
    versions: Vec<VersionOut>,
}

#[derive(Serialize)]
struct VersionOut {
    version: u64,
    files: BTreeMap<String, String>,
}

/// `session.toml` as read.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionIn {
    format_version: toml::Spanned<i64>,
    sample_rate: toml::Spanned<u32>,
    seed: u64,
    #[serde(default)]
    frames: Option<u64>,
    #[serde(default)]
    conversion: Option<toml::Spanned<String>>,
    #[serde(default)]
    library_version: Option<String>,
    provenance: Provenance,
    #[serde(default)]
    machine: Option<Machine>,
    #[serde(default)]
    boundaries: Option<toml::Spanned<BoundariesToml>>,
    #[serde(default)]
    inputs: Vec<toml::Spanned<InputToml>>,
    versions: Vec<toml::Spanned<VersionIn>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionIn {
    version: u64,
    files: BTreeMap<String, String>,
}

fn hex(hash: u64) -> String {
    format!("{hash:016x}")
}

/// The FNV-1a 64 of each file, by path.
/// A version's sample files (ADR 0056 §1): path in the folder, bytes.
type SampleFiles = Vec<(String, std::sync::Arc<[u8]>)>;

fn file_hashes(files: &[SourceFile]) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|f| (f.path.clone(), hex(fnv1a64(f.text.as_bytes()))))
        .collect()
}

/// `projects/v<version>`, relative to the session directory.
fn version_dir(version: u64) -> String {
    format!("{PROJECTS_DIR}/v{version}")
}

fn error(file: &str, line: usize, column: usize, message: String) -> Diagnostic {
    Diagnostic {
        severity: Severity::Error,
        file: file.to_owned(),
        line,
        column,
        message,
    }
}

/// A diagnostic of version `version`'s project, with its path relative to the
/// session directory.
fn rebased(version: u64, diagnostic: Diagnostic) -> Diagnostic {
    if crate::is_library_file(&diagnostic.file) {
        // A library composite's file is the program's, in no version.
        return diagnostic;
    }
    Diagnostic {
        file: format!("{}/{}", version_dir(version), diagnostic.file),
        ..diagnostic
    }
}

/// Why a [`SessionRecorder`] refused a command or could not write.
#[derive(Debug)]
pub enum SessionError {
    /// The command would not take effect, or breaks a session rule.
    Refused(String),
    /// A project or the recorded session is invalid.
    Invalid(Vec<Diagnostic>),
    /// Writing the directory failed.
    Io {
        /// The path.
        path: PathBuf,
        /// The error.
        error: io::Error,
    },
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::Refused(message) => f.write_str(message),
            SessionError::Invalid(diagnostics) => {
                for (i, diagnostic) in diagnostics.iter().enumerate() {
                    if i > 0 {
                        writeln!(f)?;
                    }
                    write!(f, "{diagnostic}")?;
                }
                Ok(())
            }
            SessionError::Io { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for SessionError {}

/// A hash as written by [`hex`]: exactly 16 lowercase hex digits.
fn parse_hex(text: &str) -> Option<u64> {
    let valid = text.len() == 16 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    valid.then(|| u64::from_str_radix(text, 16).ok()).flatten()
}

/// serde_json's message without its own " at line L column C" suffix.
fn json_message(error: &serde_json::Error) -> String {
    let text = error.to_string();
    match text.rfind(" at line ") {
        Some(at) => text[..at].to_owned(),
        None => text,
    }
}
