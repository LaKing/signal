//! Signal project loading: project and composite TOML files, validation with
//! file/line errors, and JSON Schema export (ADR 0009). The format is
//! normative in `docs/project-format.md`.
//!
//! - [`Project::load`] reads `project.toml` and `composites/*.toml` into the
//!   `signal-graph` description model ([`CompositeDef`]). Syntax errors and
//!   unknown keys are [`Diagnostic`]s with file, line and column.
//! - [`Project::plan`] builds the execution plan and maps every graph error and
//!   warning back to the instance or connection it concerns. Composites the
//!   project does not use are validated too.
//! - [`diff`]: the edit commands that turn a running project into a changed
//!   one (ADR 0006): parameter `set`s, or a structural swap.
//! - [`schema`]: the JSON Schema of both file kinds.
//! - [`session`]: session directories (`docs/session-format.md`): recording
//!   ([`session::SessionRecorder`], and [`session::LiveRecorder`] for a
//!   real-time run), reading and replaying.
//! - [`live`]: live edits from project files: [`live::ProjectWatcher`] polls a
//!   project folder, [`live::send_edit`] sends the diff to a real-time
//!   `Controller` and records it.
//! - [`provenance`]: the build's provenance for render manifests and sessions.
//! - [`write_parameter`]: a top-level instance's parameter written into
//!   `project.toml` text with `toml_edit`, keeping everything else.
//! - [`archive`]: project files (`.signal`, ADR 0025): a project folder
//!   packed into one deterministic zip, and unpacked with every entry checked.
//! - [`Project::structure`]: the structure as written, for the UI protocol's
//!   `graph` (ADR 0026 §1); [`schematic`]: the schematic's positions in
//!   `ui/schematic.toml` (ADR 0026 §3); [`patch`]: patching from the
//!   schematic, written as text (ADR 0026 §6).
//! - [`Library`]: the built-in library (ADR 0027 §4) that `lib.<name>`
//!   module references resolve to; [`vendor`]: `signal vendor`, a library
//!   composite copied into a project.

pub mod archive;
mod builder;
mod definition;
pub mod device;
mod diagnostic;
mod diff;
pub mod export;
mod facts;
mod files_out;
mod include;
pub mod inside;
mod library;
pub mod live;
mod loading;
mod locate;
mod model;
pub mod patch;
mod pattern;
mod planning;
pub mod provenance;
mod reading;
mod schema;
pub mod schematic;
pub mod session;
mod session_inputs;
mod slot;
pub mod snapshot;
mod structure;
pub mod transaction;
pub mod vendor;
mod write;

use std::collections::BTreeMap;
use std::fmt;

use std::io;
use std::path::PathBuf;

use signal_graph::{CompositeDef, ExecutionPlan};

pub use diagnostic::{Diagnostic, Severity, located};
pub use diff::{DiffOptions, ParameterChange, ProjectEdit, diff, diff_with};
pub use include::{
    IncludeInfo, MAX_DEPTH, include_folder, included_paths, includes_to_open,
    is_root as is_included_root,
};
pub use library::{LIBRARY_FOLDER, Library, LibraryComposite, is_library_file};
pub use pattern::{
    CHAIN, MAX_LANES, MAX_LENGTH, MAX_NOTES, MAX_STATES, MAX_STEP, MAX_STEPS, NOTES, PATTERNS,
    SAMPLE, STEPS, pattern_kind, sample_file,
};
pub use schema::schema;
pub use slot::{
    Auto, AutoEnd, AutoFrom, ContentNames, ContentPort, Field, Interface, InterfacePort,
    LibraryInterface, Match, PortType, Retyped, Role, SlotResolution, SlotVoices, Voice,
    content_names, interface_templates, library_interfaces, library_template, project_content,
    retyped,
};
pub use structure::{library_modules, library_parameters, modules_without_inside};
pub use write::{
    Parameters, WriteError, includes_project, own_inside_of, parameter_file, read_parameter,
    write_parameter, write_parameters, write_parameters_in, write_set_parameter,
    write_snapshot_exclude,
};

use locate::SourceMap;

use pattern::Pattern;

use builder::valid_name;

pub use files_out::{is_project_path, render_file, render_paths, retyped_by};
pub use reading::{MAX_FILE, read_regular, read_regular_to_string, read_sources};

/// The project file's path in a project folder.
pub const PROJECT_FILE: &str = "project.toml";

/// The folder of composite files in a project folder.
const COMPOSITES: &str = "composites";

/// The folder of slot interface templates in a project folder (ADR 0037 §3).
pub const INTERFACES: &str = "interfaces";

/// The plan version of a loaded project (ADR 0006).
const PLAN_VERSION: u64 = 1;

/// A project file's path (relative to the project folder, `/` separators) and
/// its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    /// E.g. `project.toml` or `composites/voice.toml`.
    pub path: String,
    /// The file's content.
    pub text: String,
}

/// Why a project folder could not be loaded.
#[derive(Debug)]
pub enum LoadError {
    /// A file or folder could not be read.
    Io {
        /// The path.
        path: PathBuf,
        /// The error.
        error: io::Error,
    },
    /// The files are not a valid project.
    Invalid(Vec<Diagnostic>),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Io { path, error } => write!(f, "{}: {error}", path.display()),
            LoadError::Invalid(diagnostics) => {
                for (i, diagnostic) in diagnostics.iter().enumerate() {
                    if i > 0 {
                        writeln!(f)?;
                    }
                    write!(f, "{diagnostic}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for LoadError {}

/// A loaded project: its settings and its graph description.
#[derive(Clone)]
pub struct Project {
    /// `[project] name`.
    pub name: String,
    /// `[project] sample_rate`.
    pub sample_rate: u32,
    /// `[project] seed`.
    pub seed: u64,
    /// Every project file as read: `project.toml` first, then the composites
    /// in path order.
    pub files: Vec<SourceFile>,
    /// The project root as a composite (named `""`, so no composite can be
    /// mistaken for it).
    pub root: CompositeDef,
    /// Every composite in `composites/`, in name order.
    pub composites: Vec<CompositeDef>,
    /// The library composites (`lib.<name>`, ADR 0027 §4) the project's
    /// files reference, transitively, in name order. Not project files:
    /// they are in neither `files` nor `composites`.
    pub library: Vec<LibraryComposite>,
    /// Every pattern in `patterns/` by name, with the index of its file
    /// (and, qualified, every included project's).
    patterns: BTreeMap<String, (usize, Pattern)>,
    spans: SourceMap,
    /// The byte offsets in `project.toml` of the `sample_rate` and `seed`
    /// values (0 for a key left out).
    settings_at: (usize, usize),
    /// ADR 0035, 0037: the projects this one includes or loads into slots,
    /// and what they bring.
    content: include::Content,
}

/// A validated plan and its warnings.
pub struct Planned {
    /// The execution plan.
    pub plan: ExecutionPlan,
    /// Graph warnings, located in the files.
    pub warnings: Vec<Diagnostic>,
    /// ADR 0042, 0043: of `warnings`, the parameter values the plan
    /// corrected (clamped to their range, or snapped to their value set),
    /// which Signal.app shows with its diagnostics.
    pub corrected: Vec<Diagnostic>,
    /// ADR 0037 §5: what the build decided for every slot (the match
    /// tables, the dropped wires, the unheard outputs), in definition then
    /// instance order. The plan carries no record of it.
    pub slots: Vec<slot::SlotResolution>,
    /// ADR 0044 §5: the composites the polyphonic slots generated
    /// (`poly:<definition>/<slot>`), which no file holds: what the
    /// schematic shows, read-only, inside such a slot.
    pub generated: Vec<CompositeDef>,
}

impl Project {
    /// The patterns of `patterns/` (`project-format.md` §12), by name, with
    /// their kind ([`NOTES`] or [`STEPS`]).
    pub fn patterns(&self) -> impl Iterator<Item = (&str, &'static str)> {
        self.patterns
            .iter()
            .map(|(name, (_, pattern))| (name.as_str(), pattern.kind))
    }
}
