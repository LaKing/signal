//! The binding check of a project's panels (ADR 0023 §4,
//! `docs/ui-controls.md` "Panels"): every `bind` of a control in a
//! `ui/*.html` file against the plan. The port must exist, and its kind and
//! shape must fit the control: a fader, knob, toggle or 2D pad binds
//! controls (the top-level parameters `commit` writes to `project.toml`), a
//! value any parameter (a control or a plan parameter port), a button an
//! event input, a meter a signal input of the audio sink, a scope signal
//! outputs or inputs. The pattern controls (`<signal-piano-roll>`,
//! `<signal-step-grid>`) bind nothing: their `pattern` attribute names a
//! pattern file of the project of the kind each edits.
//!
//! `signal ui check` runs it on the project's files and the protocol's
//! `panel.check` on the running plan, so a panel shows at load the same
//! `file:line:column` diagnostics as the command.
//!
//! The HTML is not parsed into a tree: the scanner finds the start tags of
//! `signal-*` elements and their attributes, with byte offsets, skipping
//! comments and the content of `script`, `style`, `textarea` and `title`.
//! Attribute values are checked as a browser hands them to the component,
//! with character references decoded; a diagnostic still points at the
//! source.

use signal_project::{Diagnostic, Severity};
use std::fs;
use std::path::{Path, PathBuf};

mod check;
mod project;
mod rewrite;
mod scan;
mod targets;
#[cfg(test)]
mod tests;

pub use check::{check, check_scoped};
pub use project::{check_file, check_include, check_project};
pub use rewrite::{bound_addresses, references, rewrite_bindings};
pub(crate) use scan::{Tag, scan};
pub use scan::{elements, panel_content};
pub use targets::{Scope, Targets};

/// The element that connects a panel and binds its controls.
pub const PANEL_ELEMENT: &str = "signal-panel";

/// ADR 0037 §7: the slot card, `<signal-slot bind="/deck_a">`.
pub const SLOT_ELEMENT: &str = "signal-slot";

/// The default panel's file in a project's `ui/`; without it a panel is
/// generated from `describe`.
pub const MAIN_PANEL: &str = "main.html";

/// An attribute of a start tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    /// Its name, in lower case.
    pub name: String,
    /// Its value with character references decoded, and the byte offset of
    /// its first character in the source; `None` for an attribute without `=`.
    pub value: Option<(String, usize)>,
    /// The source offset of each byte of the decoded value.
    pub offsets: Vec<usize>,
}

/// A `signal-*` start tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    /// Its name, in lower case (`signal-knob`).
    pub name: String,
    /// The byte offset of its `<`.
    pub offset: usize,
    /// Its attributes in order.
    pub attributes: Vec<Attribute>,
}

impl Element {
    /// The value of attribute `name` and its offset (the first, as HTML takes it).
    pub fn attribute(&self, name: &str) -> Option<&Attribute> {
        self.attributes.iter().find(|a| a.name == name)
    }

    /// The addresses in `bind` (space or comma separated, as the controls
    /// read it), each with its byte offset in the source.
    pub fn addresses(&self) -> Vec<(&str, usize)> {
        self.attribute("bind").map(Self::listed).unwrap_or_default()
    }

    /// The addresses in every attribute that binds a port (`bind`, every
    /// `*-bind` such as `step-bind`, and a piano roll's `audition` but
    /// `none`), each with its byte offset in the source.
    pub fn bound(&self) -> Vec<(&str, usize)> {
        let binds = |name: &str| name == "bind" || name == "audition" || name.ends_with("-bind");
        self.attributes
            .iter()
            .filter(|a| binds(&a.name))
            .flat_map(Self::listed)
            .filter(|(address, _)| *address != "none")
            .collect()
    }

    /// The addresses `bind` lists.
    fn listed(bind: &Attribute) -> Vec<(&str, usize)> {
        let Some((value, start)) = bind.value.as_ref() else {
            return Vec::new();
        };
        let at = |i: usize| bind.offsets.get(i).copied().unwrap_or(*start + i);
        let mut found = Vec::new();
        let mut from = None;
        for (i, c) in value.char_indices().chain([(value.len(), ' ')]) {
            let separator = c.is_whitespace() || c == ',';
            match (from, separator) {
                (None, false) => from = Some(i),
                (Some(begin), true) => {
                    if let Some(address) = value.get(begin..i) {
                        found.push((address, at(begin)));
                    }
                    from = None;
                }
                _ => {}
            }
        }
        found
    }
}

/// What a control binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wants {
    /// Controls: top-level parameters, which `commit` writes on release.
    Controls,
    /// Parameters: a control or a plan parameter port (shown, never edited).
    Parameters,
    /// An event input of the plan.
    EventInput,
    /// A signal input of the audio sink.
    SinkInput,
    /// Signal outputs or inputs of the plan.
    SignalPorts,
    /// Vector outputs of the plan (M2.8-7, `<signal-canvas>`).
    VectorOutputs,
}

impl Wants {
    fn text(self) -> &'static str {
        match self {
            Wants::Controls => {
                "a control (a top-level parameter, /<instance>.<parameter>, which a release \
                 commits to project.toml)"
            }
            Wants::Parameters => "a parameter (a control or a plan parameter port)",
            Wants::EventInput => "an event input of the plan",
            Wants::SinkInput => "a signal input of the audio sink",
            Wants::SignalPorts => "a signal output or input of the plan",
            Wants::VectorOutputs => "a vector output of the plan",
        }
    }
}

/// The controls of `docs/ui-controls.md`: what each binds, and how many
/// addresses (at least, at most).
fn control(name: &str) -> Option<(Wants, usize, usize)> {
    Some(match name {
        "signal-fader" | "signal-knob" | "signal-toggle" => (Wants::Controls, 1, 1),
        "signal-value" => (Wants::Parameters, 1, 1),
        "signal-xy" => (Wants::Controls, 2, 2),
        "signal-button" => (Wants::EventInput, 1, 1),
        "signal-meter" => (Wants::SinkInput, 1, 1),
        "signal-scope" => (Wants::SignalPorts, 1, 2),
        "signal-canvas" => (Wants::VectorOutputs, 1, 3),
        _ => return None,
    })
}

/// The attribute naming a pattern control's playhead output: the piano
/// roll's `position` (beats), the step grid's `step`.
fn playhead_attribute(name: &str) -> &'static str {
    if name == "signal-piano-roll" {
        "position-bind"
    } else {
        "step-bind"
    }
}

const CONTROLS: &str = "signal-fader, signal-knob, signal-xy, signal-button, signal-toggle, \
                        signal-meter, signal-scope, signal-value, signal-canvas, \
                        signal-piano-roll, signal-step-grid, signal-slot";

/// The pattern controls (ADR 0028 §7): the kind of pattern each edits. They
/// take no `bind`; their `pattern` attribute names a project pattern
/// (`patterns/<name>.toml`, `project-format.md` §12) of that kind, and an
/// optional `position-bind` / `step-bind` a signal output for the playhead.
fn pattern_control(name: &str) -> Option<&'static str> {
    match name {
        "signal-piano-roll" => Some(signal_project::NOTES),
        "signal-step-grid" => Some(signal_project::STEPS),
        _ => None,
    }
}

/// A diagnostic of the check, with the control it is about: its index among
/// the file's controls (the `signal-*` elements other than `<signal-panel>`,
/// in source order), which is how a loaded page finds the element.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The control's index; `None` for the file as a whole.
    pub control: Option<usize>,
    /// What is wrong, where.
    pub diagnostic: Diagnostic,
}

/// One checked panel file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    /// The file, relative to the project folder (`ui/main.html`).
    pub file: String,
    /// Its controls.
    pub controls: usize,
    /// The addresses bound.
    pub bindings: usize,
    /// What is wrong.
    pub findings: Vec<Finding>,
}

impl Checked {
    /// Whether any finding is an error.
    pub fn failed(&self) -> bool {
        self.findings
            .iter()
            .any(|f| f.diagnostic.severity == Severity::Error)
    }
}

/// The panel files of a project's `ui/` folder (`*.html`, not hidden), sorted.
pub fn panel_files(ui: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    match fs::read_dir(ui) {
        Ok(entries) => {
            for entry in entries {
                let path = entry?.path();
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if !name.starts_with('.') && name.ends_with(".html") && path.is_file() {
                    files.push(path);
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    files.sort();
    Ok(files)
}
