//! A session as read from its folder ([`Session`]).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use signal_core::{Registry, fnv1a64};
use signal_engine::Provenance;
use signal_graph::ExecutionPlan;
use signal_output::Conversion;

use super::boundaries::{Boundaries, Machine, latent, load_boundaries};
use super::edits::{Edit, Line};
use super::state::{end_errors, sink_of, validate};
use super::{
    BOUNDARIES_FILE, BOUNDARY_DATA_FILE, EDITS_FILE, FORMAT_VERSION, SESSION_FILE, SessionIn,
    SessionInput, error, file_hashes, hex, json_message, rebased, version_dir,
};
use crate::session_inputs::load_inputs;
use crate::{Diagnostic, LoadError, Project, Severity};

/// A validated session, ready to replay.
pub struct Session {
    /// The master rate.
    pub sample_rate: u32,
    /// The master seed.
    pub seed: u64,
    /// The frames the recorded run played (`session.toml`'s `frames`), if it
    /// recorded its end.
    pub frames: Option<u64>,
    /// How the run's audio reached the device (`session.toml`'s
    /// `conversion`), which replay applies; `None` for a session written
    /// before it was recorded, which replays as before.
    pub conversion: Option<Conversion>,
    /// The built-in library's version (the app's MAJOR.MINOR, ADR 0027 §4)
    /// of the build that recorded it; `None` for a session written before
    /// it was recorded.
    pub library_version: Option<String>,
    /// The build that recorded it.
    pub provenance: Provenance,
    /// The machine that recorded it (M2.7-8); `None` for a session written
    /// before it was recorded.
    pub machine: Option<Machine>,
    /// Every plan version's project, by version.
    pub versions: Vec<Project>,
    /// Every plan version's plan, by version, its `version` set to it.
    pub plans: Vec<ExecutionPlan>,
    /// The commands, in `edits.jsonl` order.
    pub edits: Vec<Edit>,
    /// The latent modules' due-block outcomes (M2.7-4); `None` for a session
    /// without (written before them, or of a project without latent modules).
    pub boundaries: Option<Boundaries>,
    /// The capture sides' records (ADR 0038 §9); empty for a session
    /// without sources, or written before inputs were recorded.
    pub inputs: Vec<SessionInput>,
}

impl Session {
    /// Reads and validates the session directory `dir` with the module types
    /// of `registry`. Diagnostics name files relative to `dir`, with line and
    /// column where they apply; a file that cannot be read is an I/O error.
    pub fn load(dir: &Path, registry: &Registry) -> Result<Session, LoadError> {
        let read = |name: &str| {
            let path = dir.join(name);
            fs::read(&path).map_err(|error| LoadError::Io { path, error })
        };
        let text_of = |name: &str, bytes: Vec<u8>| {
            String::from_utf8(bytes).map_err(|_| {
                LoadError::Invalid(vec![error(name, 1, 1, "the file is not UTF-8".to_owned())])
            })
        };
        let text = text_of(SESSION_FILE, read(SESSION_FILE)?)?;
        let file: SessionIn = toml::from_str(&text).map_err(|e| {
            let offset = e.span().map_or(0, |s| s.start);
            let message = e.message().trim().to_owned();
            LoadError::Invalid(vec![Diagnostic::at(
                Severity::Error,
                SESSION_FILE,
                &text,
                offset,
                message,
            )])
        })?;
        let at = |offset: usize, message: String| {
            Diagnostic::at(Severity::Error, SESSION_FILE, &text, offset, message)
        };

        let mut diagnostics = Vec::new();
        if *file.format_version.get_ref() != FORMAT_VERSION {
            diagnostics.push(at(
                file.format_version.span().start,
                format!(
                    "unsupported format_version {}; this version of Signal reads {FORMAT_VERSION}",
                    file.format_version.get_ref()
                ),
            ));
        }
        if *file.sample_rate.get_ref() == 0 {
            diagnostics.push(at(
                file.sample_rate.span().start,
                "sample_rate must be at least 1".to_owned(),
            ));
        }
        if file.versions.is_empty() {
            diagnostics.push(at(0, "the session lists no versions".to_owned()));
        }
        let conversion = file.conversion.as_ref().map(|name| {
            let found = Conversion::from_name(name.get_ref());
            if found.is_none() {
                diagnostics.push(at(
                    name.span().start,
                    format!(
                        "unknown conversion \"{}\"; it is \"{}\" or \"{}\"",
                        name.get_ref(),
                        Conversion::Device.name(),
                        Conversion::Plain.name()
                    ),
                ));
            }
            found
        });
        if !diagnostics.is_empty() {
            return Err(LoadError::Invalid(diagnostics));
        }

        let mut versions = Vec::new();
        let mut plans = Vec::new();
        let mut sink = None;
        for (index, entry) in file.versions.iter().enumerate() {
            let version = index as u64;
            let span = entry.span().start;
            let entry = entry.get_ref();
            if entry.version != version {
                diagnostics.push(at(
                    span,
                    format!(
                        "version {} is listed in place of version {version}; versions are 0, 1, 2, … in order",
                        entry.version
                    ),
                ));
                continue;
            }
            let project = match Project::load(&dir.join(version_dir(version))) {
                Ok(project) => project,
                Err(LoadError::Invalid(found)) => {
                    diagnostics.extend(found.into_iter().map(|d| rebased(version, d)));
                    continue;
                }
                Err(error) => return Err(error),
            };
            // ADR 0035 §13: with its includes' files under `includes/`.
            let mut present = file_hashes(&project.session_copy());
            present.extend(
                project
                    .session_samples()
                    .iter()
                    .map(|(path, bytes)| (path.clone(), hex(fnv1a64(bytes)))),
            );
            for (path, hash) in &present {
                match entry.files.get(path) {
                    Some(recorded) if recorded == hash => {}
                    Some(recorded) => diagnostics.push(error(
                        &format!("{}/{path}", version_dir(version)),
                        1,
                        1,
                        format!(
                            "the file's FNV-1a 64 is {hash}; session.toml records {recorded} (the copy was changed)"
                        ),
                    )),
                    None => diagnostics.push(error(
                        &format!("{}/{path}", version_dir(version)),
                        1,
                        1,
                        format!("session.toml does not list this file under version {version}"),
                    )),
                }
            }
            for path in entry.files.keys().filter(|p| !present.contains_key(*p)) {
                diagnostics.push(at(
                    span,
                    format!(
                        "version {version} lists {path}, which {}/ does not have",
                        version_dir(version)
                    ),
                ));
            }
            match project.plan(registry) {
                Ok(planned) => {
                    let mut plan = planned.plan;
                    plan.version = version;
                    match (sink_of(&project, &plan), &sink) {
                        (Err(found), _) => {
                            diagnostics.extend(found.into_iter().map(|d| rebased(version, d)));
                        }
                        (Ok(found), None) => sink = Some(found),
                        (Ok((address, width)), Some((first, first_width))) => {
                            if address != *first || width != *first_width {
                                diagnostics.push(rebased(
                                    version,
                                    project.instance_error(
                                        &address,
                                        format!(
                                            "{address}: the audio sink must stay {first} with {first_width} inputs in every version of a session"
                                        ),
                                    ),
                                ));
                            }
                        }
                    }
                    plans.push(plan);
                }
                Err(found) => diagnostics.extend(found.into_iter().map(|d| rebased(version, d))),
            }
            versions.push(project);
        }
        // Report the project copies' errors even when edits.jsonl is unreadable.
        let edits_text = match read(EDITS_FILE) {
            Err(_) if !diagnostics.is_empty() => return Err(LoadError::Invalid(diagnostics)),
            bytes => text_of(EDITS_FILE, bytes?)?,
        };
        let mut edits = Vec::new();
        let lines = edits_text.strip_suffix('\n').unwrap_or(&edits_text);
        if !lines.is_empty() {
            for (i, text) in lines.split('\n').enumerate() {
                let line = i + 1;
                match serde_json::from_str::<Line>(text) {
                    Ok(parsed) => match parsed.edit() {
                        Ok(edit) => edits.push((line, edit)),
                        Err(message) => diagnostics.push(error(EDITS_FILE, line, 1, message)),
                    },
                    Err(e) => diagnostics.push(error(
                        EDITS_FILE,
                        line,
                        e.column().max(1),
                        json_message(&e),
                    )),
                }
            }
        }
        if !diagnostics.is_empty() {
            return Err(LoadError::Invalid(diagnostics));
        }
        let mut diagnostics = validate(&edits, &plans);
        diagnostics.extend(end_errors(&edits, file.frames));
        if !diagnostics.is_empty() {
            return Err(LoadError::Invalid(diagnostics));
        }
        let boundaries = match &file.boundaries {
            None => None,
            Some(table) => {
                let span = table.span().start;
                let table = table.get_ref();
                let lines = text_of(BOUNDARIES_FILE, read(BOUNDARIES_FILE)?)?;
                let data = if table.data {
                    Some(read(BOUNDARY_DATA_FILE)?)
                } else {
                    None
                };
                let found = load_boundaries(
                    table,
                    &lines,
                    data.as_deref(),
                    (&edits, &plans, file.frames),
                );
                match found {
                    Ok(boundaries) => Some(boundaries),
                    Err(mut found) => {
                        for d in &mut found {
                            if d.file == SESSION_FILE {
                                *d = at(span, d.message.clone());
                            }
                        }
                        return Err(LoadError::Invalid(found));
                    }
                }
            }
        };

        let inputs = load_inputs(&file.inputs, |name| read(name), at, file.frames)?;

        Ok(Session {
            sample_rate: *file.sample_rate.get_ref(),
            seed: file.seed,
            frames: file.frames,
            conversion: conversion.flatten(),
            library_version: file.library_version,
            provenance: file.provenance,
            machine: file.machine,
            versions,
            plans,
            edits: edits.into_iter().map(|(_, e)| e).collect(),
            boundaries,
            inputs,
        })
    }

    /// Whether any version has a module with a declared latency.
    pub fn latent(&self) -> bool {
        latent(&self.plans.iter().collect::<Vec<_>>())
    }

    /// The library composites (ADR 0027 §4) that any version's plan
    /// instantiates, with their content hashes as this build's library has
    /// them: what `[provenance]`'s `library_composite_hashes` records for the
    /// recording build, and what `signal replay` compares it with.
    pub fn library_hashes(&self) -> BTreeMap<String, String> {
        self.versions
            .iter()
            .flat_map(Project::library_hashes)
            .collect()
    }

    /// The default replay length: the recorded end, else the last command's
    /// frame, then one second.
    pub fn default_frames(&self) -> u64 {
        if let Some(frames) = self.frames {
            return frames;
        }
        let end = self.edits.last().map_or(0, |e| e.frame.0.saturating_add(1));
        end.saturating_add(u64::from(self.sample_rate))
    }
}
