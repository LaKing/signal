//! What records a run as a session: [`SessionRecorder`].

use std::path::Path;
use std::{fs, io};

use signal_core::{EventPayload, Frame, InstanceAddress, PortAddress, Registry, fnv1a64};
use signal_engine::{ExternalEvent, Provenance};
use signal_graph::ExecutionPlan;
use signal_output::Conversion;

use super::boundaries::{
    Boundaries, BoundariesToml, BoundaryKind, Device, Machine, boundary_line, latent,
};
use super::edits::{Command, Edit, EditKind};
use super::state::{State, end_errors, validate};
use super::{
    BOUNDARIES_FILE, BOUNDARY_DATA_FILE, EDITS_FILE, FORMAT_VERSION, SESSION_FILE, SampleFiles,
    SessionError, SessionInput, SessionOut, VersionOut, file_hashes, hex, input_file, version_dir,
};
use crate::session_inputs::{InputToml, write_input};
use crate::{Project, SourceFile};

/// A suspend or resume reserved by [`SessionRecorder::edit`], to push with
/// `Engine::push_suspend`/`push_resume` and record with
/// [`SessionRecorder::applied_edit`] once the engine has accepted it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingEdit {
    /// Suspend or resume.
    pub kind: EditKind,
    /// The instance.
    pub address: InstanceAddress,
    /// The effective frame: push the edit stamped for it.
    pub frame: Frame,
    /// Its seq in the session.
    pub seq: u64,
}

/// Records a session as it is played (control-thread code; it allocates).
///
/// Recording is two-phase, so the session holds exactly what the engine
/// accepted. [`event`](SessionRecorder::event) and
/// [`edit`](SessionRecorder::edit) compute the effective frame by the
/// engine's rule, reserve a seq and check the command against the version
/// running now; the caller pushes what they return and, if the engine accepts
/// it, calls [`applied_event`](SessionRecorder::applied_event) or
/// [`applied_edit`](SessionRecorder::applied_edit). A push the engine hands
/// back is not recorded (its seq stays unused). Record a swap
/// ([`applied_swap`](SessionRecorder::applied_swap)) before input meant for
/// the instances it adds.
///
/// A run that is not recorded keeps the same bookkeeping without the
/// history ([`without_history`](SessionRecorder::without_history)): the
/// seqs, the frames the effective-frame rule needs, the version running and
/// the next version number, but no version's files or plan and no command,
/// so its memory stays bounded however long it plays and however often it
/// is edited.
pub struct SessionRecorder {
    pub(super) sample_rate: u32,
    pub(super) seed: u64,
    pub(super) provenance: Provenance,
    /// The machine (M2.7-8): this one, with the devices the driver sets
    /// ([`set_devices`](SessionRecorder::set_devices)).
    pub(super) machine: Machine,
    /// The files (`Project::session_copy`) and plan of every version (none
    /// without history).
    pub(super) versions: Vec<(Vec<SourceFile>, ExecutionPlan, SampleFiles)>,
    /// How many versions there have been: the next version's number.
    version_count: u64,
    /// Whether versions and commands are kept, to be written as a session.
    pub(super) history: bool,
    /// The recorded commands (none without history).
    pub(super) edits: Vec<Edit>,
    next_seq: u64,
    last_event: Frame,
    last_edit: Frame,
    last_swap: Option<Frame>,
    pub(super) state: State,
    /// The recorded end ([`set_end`](SessionRecorder::set_end)).
    pub(super) end: Option<u64>,
    /// The boundary records ([`set_boundaries`](SessionRecorder::set_boundaries)).
    pub(super) boundaries: Option<Boundaries>,
    /// The capture sides' records ([`set_inputs`](SessionRecorder::set_inputs)).
    pub(super) inputs: Vec<SessionInput>,
}

impl SessionRecorder {
    /// A recorder for an engine built from `initial` (version 0) with this
    /// sample rate and seed. `provenance` is the build's, as a render
    /// manifest records it; its file hashes are set to `initial`'s.
    pub fn new(
        initial: &Project,
        registry: &Registry,
        sample_rate: u32,
        seed: u64,
        mut provenance: Provenance,
    ) -> Result<SessionRecorder, SessionError> {
        provenance.project_file_hashes = file_hashes(&initial.files);
        // Version 0's; every swap adds its version's (`applied_swap_as`).
        provenance.library_composite_hashes = initial.library_hashes();
        // ADR 0035 §13: a session of a host with includes records them; each
        // version's copy holds their files (`Project::session_copy`).
        provenance
            .project_file_hashes
            .extend(initial.include_file_hashes());
        provenance
            .project_file_hashes
            .extend(initial.sample_file_hashes());
        provenance.included_projects = initial.included_projects();
        provenance.library_interface_hashes = initial.library_interface_hashes();
        if i64::try_from(seed).is_err() {
            return Err(SessionError::Refused(format!(
                "seed {seed} does not fit a session file (at most 2^63 - 1)"
            )));
        }
        let mut plan = initial.plan(registry).map_err(SessionError::Invalid)?.plan;
        plan.version = 0;
        Ok(SessionRecorder {
            sample_rate,
            seed,
            provenance,
            machine: Machine::here(Vec::new()),
            state: State::new(&plan, 0),
            versions: vec![(initial.session_copy(), plan, initial.session_samples())],
            version_count: 1,
            history: true,
            edits: Vec::new(),
            next_seq: 1,
            last_event: Frame::ZERO,
            last_edit: Frame::ZERO,
            last_swap: None,
            end: None,
            boundaries: None,
            inputs: Vec::new(),
        })
    }

    /// The same recorder keeping no history: for a run that is not recorded.
    /// It numbers versions and seqs and checks commands as a recording one
    /// does, but keeps no version's files or plan and no command, so what it
    /// holds does not grow with the run. Such a recorder cannot be written
    /// ([`write`](SessionRecorder::write) refuses).
    pub fn without_history(mut self) -> SessionRecorder {
        self.history = false;
        self.versions = Vec::new();
        self.edits = Vec::new();
        self
    }

    /// Whether it keeps the run's history (it was not made
    /// [`without_history`](SessionRecorder::without_history)).
    pub fn keeps_history(&self) -> bool {
        self.history
    }

    /// How many versions and commands it holds: grows with the run when it
    /// keeps history, at most 0 without.
    pub fn retained(&self) -> usize {
        self.versions.len() + self.edits.len()
    }

    /// The external event to push for `payload` to `target`, stamped `stamp`,
    /// with `next_frame` the engine's next frame. Its frame is the effective
    /// frame, `max(stamp, next_frame, the last recorded event's frame)`, and
    /// its sequence number a new seq. Refused if the version running now would
    /// discard it.
    pub fn event(
        &mut self,
        stamp: Frame,
        next_frame: Frame,
        target: PortAddress,
        payload: EventPayload,
    ) -> Result<ExternalEvent, SessionError> {
        let frame = stamp.max(next_frame).max(self.last_event);
        let command = Command::Event { target, payload };
        self.state
            .check(frame, &command)
            .map_err(SessionError::Refused)?;
        let Command::Event { target, payload } = command else {
            return Err(SessionError::Refused("not an event".to_owned()));
        };
        Ok(ExternalEvent {
            frame,
            sequence: self.reserve(),
            target,
            payload,
        })
    }

    /// Records an event the engine accepted (`push_external` returned `Ok`),
    /// at its effective frame `event.frame`. Refused, like
    /// [`event`](SessionRecorder::event), if the version running at that
    /// frame would discard it.
    pub fn applied_event(&mut self, event: &ExternalEvent) -> Result<(), SessionError> {
        if event.frame < self.last_event {
            return Err(SessionError::Refused(format!(
                "event {} at frame {} comes before the last recorded event (frame {})",
                event.sequence, event.frame.0, self.last_event.0
            )));
        }
        let command = Command::Event {
            target: event.target.clone(),
            payload: event.payload,
        };
        self.state
            .check(event.frame, &command)
            .map_err(SessionError::Refused)?;
        self.last_event = event.frame;
        self.next_seq = self.next_seq.max(event.sequence.saturating_add(1));
        if self.history {
            self.edits.push(Edit {
                frame: event.frame,
                seq: event.sequence,
                command,
            });
        }
        Ok(())
    }

    /// The suspend or resume to push for `address`, stamped `stamp`, with
    /// `next_frame` the engine's next frame. Its frame is the effective frame,
    /// `max(stamp, next_frame, the last recorded edit's frame)`. Refused if the
    /// engine would discard it.
    pub fn edit(
        &mut self,
        kind: EditKind,
        stamp: Frame,
        next_frame: Frame,
        address: InstanceAddress,
    ) -> Result<PendingEdit, SessionError> {
        let frame = stamp.max(next_frame).max(self.last_edit);
        let command = Command::Edit {
            kind,
            address: address.clone(),
        };
        self.state
            .check(frame, &command)
            .map_err(SessionError::Refused)?;
        Ok(PendingEdit {
            kind,
            address,
            frame,
            seq: self.reserve(),
        })
    }

    /// Records an edit the engine accepted (`push_suspend`/`push_resume`
    /// returned `Ok`).
    pub fn applied_edit(&mut self, edit: PendingEdit) -> Result<(), SessionError> {
        let command = Command::Edit {
            kind: edit.kind,
            address: edit.address,
        };
        if edit.frame < self.last_edit {
            return Err(SessionError::Refused(format!(
                "an edit at frame {} comes before the last recorded edit (frame {})",
                edit.frame.0, self.last_edit.0
            )));
        }
        self.state
            .check(edit.frame, &command)
            .map_err(SessionError::Refused)?;
        self.state.apply(edit.frame, &command);
        self.last_edit = edit.frame;
        self.next_seq = self.next_seq.max(edit.seq.saturating_add(1));
        if self.history {
            self.edits.push(Edit {
                frame: edit.frame,
                seq: edit.seq,
                command,
            });
        }
        Ok(())
    }

    /// The version the next swap will record: set it as the swapped-in plan's
    /// `version` before `Engine::prepare_swap`, so the log's `plan_version`
    /// names it.
    pub fn next_version(&self) -> u64 {
        self.version_count
    }

    /// Records a swap to `project`, committed for `frame` (the engine's next
    /// frame at the commit), and returns its version.
    pub fn applied_swap(
        &mut self,
        frame: Frame,
        project: &Project,
        registry: &Registry,
    ) -> Result<u64, SessionError> {
        self.applied_swap_as(frame, self.next_seq, project, registry)
    }

    /// [`applied_swap`](SessionRecorder::applied_swap) with the seq `seq`,
    /// which the caller chose (a [`Controller`](signal_output::Controller)'s
    /// command id).
    pub fn applied_swap_as(
        &mut self,
        frame: Frame,
        seq: u64,
        project: &Project,
        registry: &Registry,
    ) -> Result<u64, SessionError> {
        if self.last_swap.is_some_and(|last| frame <= last) {
            return Err(SessionError::Refused(format!(
                "a swap at frame {} after one at frame {}; at most one swap per frame, in order",
                frame.0,
                self.last_swap.map_or(0, |f| f.0)
            )));
        }
        let version = self.next_version();
        let mut plan = project.plan(registry).map_err(SessionError::Invalid)?.plan;
        plan.version = version;
        self.state.swap(&plan, version);
        self.version_count += 1;
        self.last_swap = Some(frame);
        self.next_seq = self.next_seq.max(seq.saturating_add(1));
        if !self.history {
            return Ok(version);
        }
        self.versions
            .push((project.session_copy(), plan, project.session_samples()));
        // ADR 0027 §4: the library composites of every version, so a swap
        // that brings one in is recorded too (`Session::library_hashes`).
        self.provenance
            .library_composite_hashes
            .extend(project.library_hashes());
        self.edits.push(Edit {
            frame,
            seq,
            command: Command::Swap { version },
        });
        Ok(version)
    }

    /// Records the session's end: the run played `frames` frames, and replay
    /// renders that many by default (`session.toml`'s `frames`). Refused if a
    /// recorded command lies at or after it.
    pub fn set_end(&mut self, frames: u64) -> Result<(), SessionError> {
        if let Some(edit) = self.edits.iter().find(|e| e.frame.0 >= frames) {
            return Err(SessionError::Refused(format!(
                "the session cannot end at frame {frames}: seq {} applies at frame {}",
                edit.seq, edit.frame.0
            )));
        }
        self.end = Some(frames);
        Ok(())
    }

    /// The recorded end, if any.
    pub fn end(&self) -> Option<u64> {
        self.end
    }

    /// Whether any version has a module with a declared latency: only then
    /// does a session hold boundary records.
    pub fn latent(&self) -> bool {
        latent(&self.versions.iter().map(|(_, p, _)| p).collect::<Vec<_>>())
    }

    /// Records the outcomes at latent modules' due blocks (M2.7-4). Written
    /// only if some version has a latent module.
    pub fn set_boundaries(&mut self, mut boundaries: Boundaries) {
        boundaries.records.sort_by(|a, b| {
            (a.frame, a.instance.to_string()).cmp(&(b.frame, b.instance.to_string()))
        });
        self.boundaries = Some(boundaries);
    }

    /// The boundary records, if set.
    pub fn boundaries(&self) -> Option<&Boundaries> {
        self.boundaries.as_ref()
    }

    /// Records the capture sides' records (ADR 0038 §9): one per source of
    /// the plans, written as `[[inputs]]` and `inputs/<slot>.f32`.
    /// [`LiveRecorder::finish`](crate::session::live::LiveRecorder::finish) sets them for a run given its records
    /// ([`LiveRecorder::with_inputs`](crate::session::live::LiveRecorder::with_inputs)).
    pub fn set_inputs(&mut self, inputs: Vec<SessionInput>) {
        self.inputs = inputs;
    }

    /// The capture sides' records.
    pub fn inputs(&self) -> &[SessionInput] {
        &self.inputs
    }

    /// Records the compute devices the run used (M2.7-8): the GPU adapters
    /// of its latent modules, which the driver knows and the engine does
    /// not. The CPU architecture is recorded without asking.
    pub fn set_devices(&mut self, devices: Vec<Device>) {
        self.machine.devices = devices;
    }

    /// The machine recorded (`[machine]`, M2.7-8).
    pub fn machine(&self) -> &Machine {
        &self.machine
    }

    /// A new seq.
    fn reserve(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = seq.saturating_add(1);
        seq
    }

    /// The recorded commands in `edits.jsonl` order.
    pub fn edits(&self) -> Vec<Edit> {
        let mut edits = self.edits.clone();
        edits.sort_by_key(|e| (e.frame, e.seq));
        edits
    }

    /// Writes the session directory `dir`, which must not exist or be empty.
    /// The session is validated first, as [`Session::load`](crate::session::load::Session::load) would; an invalid
    /// one is not written.
    pub fn write(&self, dir: &Path) -> Result<(), SessionError> {
        if !self.history {
            return Err(SessionError::Refused(
                "the run was not recorded: its recorder kept no history".to_owned(),
            ));
        }
        let edits = self.edits();
        let numbered: Vec<(usize, Edit)> = edits
            .iter()
            .enumerate()
            .map(|(i, e)| (i + 1, e.clone()))
            .collect();
        let plans: Vec<ExecutionPlan> = self.versions.iter().map(|(_, p, _)| p.clone()).collect();
        let mut diagnostics = validate(&numbered, &plans);
        diagnostics.extend(end_errors(&numbered, self.end));
        if !diagnostics.is_empty() {
            return Err(SessionError::Invalid(diagnostics));
        }

        let io = |path: &Path| {
            let path = path.to_owned();
            move |error| SessionError::Io { path, error }
        };
        match fs::read_dir(dir) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    return Err(SessionError::Refused(format!(
                        "{} is not empty; a session is written into a new directory",
                        dir.display()
                    )));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(io(dir)(error)),
        }

        let boundaries = self.boundaries.as_ref().filter(|_| self.latent());
        let data: Option<Vec<u8>> = boundaries.filter(|b| b.data).map(|b| {
            b.records
                .iter()
                .filter_map(|r| match &r.outcome {
                    BoundaryKind::Delivered {
                        words: Some(words), ..
                    } => Some(words),
                    _ => None,
                })
                .flatten()
                .flat_map(|w| w.to_le_bytes())
                .collect()
        });
        let session = SessionOut {
            format_version: FORMAT_VERSION,
            sample_rate: self.sample_rate,
            seed: self.seed,
            frames: self.end,
            // The real-time runner's conversion: what the device received.
            conversion: Conversion::Device.name(),
            library_version: signal_lib::VERSION,
            provenance: &self.provenance,
            machine: &self.machine,
            boundaries: boundaries.map(|b| BoundariesToml {
                complete: b.complete,
                data: b.data,
                delivered: b.delivered,
                missed: b.missed,
                lost: b.lost,
                reason: b.reason.clone(),
                data_fnv1a64: data.as_ref().map(|d| hex(fnv1a64(d))),
            }),
            inputs: self.inputs.iter().map(InputToml::of).collect(),
            versions: self
                .versions
                .iter()
                .enumerate()
                .map(|(version, (files, _, samples))| {
                    let mut files = file_hashes(files);
                    files.extend(
                        samples
                            .iter()
                            .map(|(path, bytes)| (path.clone(), hex(fnv1a64(bytes)))),
                    );
                    VersionOut {
                        version: version as u64,
                        files,
                    }
                })
                .collect(),
        };
        let text = toml::to_string(&session)
            .map_err(|e| SessionError::Refused(format!("writing session.toml: {e}")))?;
        fs::create_dir_all(dir).map_err(io(dir))?;
        let path = dir.join(SESSION_FILE);
        fs::write(&path, text).map_err(io(&path))?;
        for (version, (files, _, samples)) in self.versions.iter().enumerate() {
            let root = dir.join(version_dir(version as u64));
            let texts = files.iter().map(|f| (f.path.as_str(), f.text.as_bytes()));
            // ADR 0056 §1: a version's sample files beside its texts.
            let bytes = samples.iter().map(|(p, b)| (p.as_str(), &b[..]));
            for (relative, content) in texts.chain(bytes) {
                let path = root.join(relative);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(io(parent))?;
                }
                fs::write(&path, content).map_err(io(&path))?;
            }
        }
        let mut log = String::new();
        for edit in &edits {
            log.push_str(&edit.to_line());
            log.push('\n');
        }
        let path = dir.join(EDITS_FILE);
        fs::write(&path, log).map_err(io(&path))?;
        if let Some(boundaries) = boundaries {
            let mut lines = String::new();
            for record in &boundaries.records {
                lines.push_str(&boundary_line(record));
                lines.push('\n');
            }
            let path = dir.join(BOUNDARIES_FILE);
            fs::write(&path, lines).map_err(io(&path))?;
        }
        if let Some(data) = data {
            let path = dir.join(BOUNDARY_DATA_FILE);
            fs::write(&path, data).map_err(io(&path))?;
        }
        for input in &self.inputs {
            if let Some(words) = &input.words {
                let path = dir.join(input_file(&input.address));
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(io(parent))?;
                }
                write_input(&path, words).map_err(io(&path))?;
            }
        }
        Ok(())
    }
}
