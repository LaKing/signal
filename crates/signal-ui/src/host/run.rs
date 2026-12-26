//! The run: its build, install, poll and stop, the instances the fault guard
//! mutes, and the device wait.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::json;
use signal_audio::{ChannelMap, CoreAudioDriver, Scheduling, rt_thread};
use signal_engine::RealtimeConfig;
use signal_graph::ExecutionPlan;
use signal_output::{Controller, Meter, NullDriver, VectorUnbound, realtime_routed};
use signal_project::live::{Both, ProjectWatcher};
use signal_project::session::{LiveRecorder, SessionRecorder, sink_of};
use signal_project::{LoadError, Project, located};

use crate::panel::Panel;
use crate::player::{Backend, Input, Output, live_rate, open_input, open_output};

use super::controls::plan_base;
use super::setup_keys::device_name;
use super::subs::Stream;
use super::watch::Retry;
use super::{Host, lines, with};

mod device;
mod muted;
#[cfg(test)]
mod tests;

pub(super) use device::DeviceWait;
pub(super) use muted::{Muted, Observed, module_at, muted_message, take_muted};

/// Stops a run on this thread; its Runner and streams are dropped here.
pub(super) fn stop(mut run: Run) {
    let _ = run.output.stop();
}

/// One run: from a start (the first, or `setup.apply`) to its stop.
pub(super) struct Run {
    /// ADR 0057: its external I/O (Art-Net, OSC, MIDI), kept for the run.
    pub(super) external: crate::external::External,
    pub(super) output: Output,
    pub(super) input: Option<Input>,
    pub(super) controller: Controller,
    pub(super) live: LiveRecorder,
    pub(super) current: Project,
    pub(super) watcher: Option<ProjectWatcher>,
    pub(super) watched: Instant,
    /// When the secondary devices were last polled (ADR 0052 §6).
    pub(super) polled: Instant,
    /// A reload that failed for a reason outside the files: tried again
    /// after `wait`, doubled each time it fails the same way.
    pub(super) retry: Option<Retry>,
    /// The `project.toml` text `current` is known to hold (read before the
    /// last reload that applied, or written by a commit it took); `None`
    /// when not known.
    pub(super) file: Option<String>,
    pub(super) rate: u32,
    pub(super) buffer: u32,
    pub(super) threads: u32,
    pub(super) width: usize,
    pub(super) input_channels: usize,
    pub(super) device: String,
    /// The engine's plan version last described.
    pub(super) version: u64,
    pub(super) failure_reported: bool,
    /// The instances the fault guard muted in this run, in the order
    /// reported: each stays silent until the project plays again.
    pub(super) muted: Vec<Muted>,
    /// Signal.app's note for them (`app.muted`), made when they change.
    pub(super) muted_note: Option<String>,
    /// The members addresses of the sleep groups asleep now, as observed
    /// (ADR 0044 §11): `describe.asleep` and the `sleep` pushes.
    pub(super) asleep: BTreeSet<String>,
    /// The log records the runner and the engine had dropped when last
    /// polled; once it grows, a fault record may have been lost.
    pub(super) log_dropped: u64,
    /// Whether the run dropped log records.
    pub(super) log_lost: bool,
    /// Why the audio system stopped the output's stream, once reported
    /// (`signal ui`, `signal mcp`: the run is kept, so what it recorded is
    /// written, and the command ends with it).
    pub(super) fault: Option<String>,
    /// How the workers are scheduled (app mode: the status line).
    pub(super) scheduling: Option<Scheduling>,
}

/// How often the host polls a run's secondary devices (ADR 0052 §6).
const SECONDARY_POLL: Duration = Duration::from_millis(500);

/// How often the host looks whether the device list changed
/// ([`Host::watch_devices`]).
const DEVICE_LOOK: Duration = Duration::from_millis(500);

impl Host {
    /// Plays the folder's project: with the first run's options, or with
    /// the Setup's (as the dialog's Apply plays again).
    pub(super) fn build(&self, first: bool) -> Result<(Run, Vec<String>), String> {
        let dir = &self.opening.dir;
        // Read before the load: a later edit makes it differ from the file.
        let file =
            signal_project::read_regular_to_string(dir.join(signal_project::PROJECT_FILE)).ok();
        let project = Project::load(dir).map_err(|error| match error {
            LoadError::Invalid(diagnostics) => lines(&located(dir, diagnostics)),
            error => error.to_string(),
        })?;
        let mut plan = project
            .plan(&self.registry)
            .map_err(|d| lines(&located(dir, d)))?
            .plan;
        plan.version = 0;
        let (_, width) = sink_of(&project, &plan).map_err(|d| lines(&located(dir, d)))?;
        let seed = project.seed;
        // ADR 0038 (M4.1): several play sides, or roles the Setup binds
        // (devices.local.toml over it), are routed by `crate::devices`.
        let (setup, mut notes) = crate::devices::effective_setup(&self.setup, &self.local_dir());
        let sides = signal_project::device::play_sides(&project, &plan);
        let routed = crate::devices::routed(&setup, &sides);
        // ADR 0036: the run plays at the rate the output runs at, never
        // switching it (the owner's decision of 2026-10-23).
        let (rate, notice) = match (&self.backend, first) {
            (Backend::CoreAudio, true) => {
                let selector = self.first.device.clone().map_or(
                    signal_audio::DeviceSelector::Default,
                    signal_audio::DeviceSelector::Name,
                );
                signal_audio::live_rate(&selector, project.sample_rate).map_or(
                    (project.sample_rate, None),
                    |(name, rate)| {
                        let notice = signal_audio::rate_notice(
                            &name,
                            &project.name,
                            project.sample_rate,
                            rate,
                        );
                        (rate, notice)
                    },
                )
            }
            (Backend::Null(_), true) => (project.sample_rate, None),
            (_, false) => live_rate(
                &self.backend,
                &self.devices,
                &setup,
                project.sample_rate,
                &project.name,
            ),
        };
        notes.extend(notice);
        notes.extend(project.sample_notes(rate));
        let mut sinks = Vec::new();
        let mut mixes = Vec::new();
        let mut width = width;
        let (mut output, buffer, threads) = if routed {
            let mut setup = setup.clone();
            if first {
                setup.output = self
                    .first
                    .device
                    .clone()
                    .map(|name| crate::setup::DeviceEntry {
                        name,
                        id: None,
                        signature: String::new(),
                    });
                setup.buffer = self.first.buffer;
            }
            let (output, routing) = crate::player::open_routed(
                &self.backend,
                &self.devices,
                &setup,
                rate,
                &sides,
                seed,
                &mut notes,
            )?;
            sinks = routing.addresses();
            mixes = routing.mixes();
            width = routing.width();
            let threads = if first {
                self.first.threads
            } else {
                self.setup.cpu_workers.unwrap_or(0)
            };
            (output, setup.buffer, threads)
        } else if first {
            let output = match &self.backend {
                Backend::CoreAudio => Output::Device(Box::new(
                    CoreAudioDriver::open(
                        self.first.device.as_deref(),
                        rate,
                        self.first.buffer,
                        width,
                    )
                    .map_err(|e| e.to_string())?,
                )),
                Backend::Null(_) => Output::Null(
                    Box::new(NullDriver::new(rate, width, seed)),
                    ChannelMap::new(width, width),
                ),
            };
            (output, self.first.buffer, self.first.threads)
        } else {
            // The Setup with this project's devices.local.toml over it.
            let output = open_output(
                &self.backend,
                &self.devices,
                &setup,
                rate,
                width,
                seed,
                &mut notes,
            )?;
            (
                output,
                self.setup.buffer,
                self.setup.cpu_workers.unwrap_or(0),
            )
        };
        // ADR 0038 §7: the project's inputs, from the capture roles of the
        // Setup (devices.local.toml over it).
        let captures = signal_project::device::capture_sides(&project, &plan);
        let specs = crate::player::capture_specs(
            &self.backend,
            &self.devices,
            &setup,
            &captures,
            &mut notes,
        );
        output.set_captures(
            specs.clone(),
            crate::player::input_record_frames(rate, self.recording),
        );
        // ADR 0036: the period the device runs at (its own while in use).
        let buffer = output.period().unwrap_or(buffer);
        let mut config = RealtimeConfig::with_buffer(rate, seed, u64::from(buffer));
        config.engine.threads = threads as usize;
        config.rt = self.rt;
        if self.boundary_data {
            // About a second of delivered results per latent instance.
            let latent = plan
                .instances
                .iter()
                .filter(|i| i.descriptor.latency.is_some())
                .count();
            config.engine.record_boundary_data = true;
            config.boundary_data = (rate as usize).saturating_mul(latent.max(1));
        }
        let (mut runner, controller) = realtime_routed(
            &plan,
            &self.registry,
            config,
            Some(rt_thread::mach_semaphores),
            &sinks,
        )
        .map_err(|e| e.to_string())?;
        // ADR 0038 §5: each side in its role's layout.
        runner.convert(mixes);
        runner.set_ceiling(self.ceiling);
        let recorder = SessionRecorder::new(
            &project,
            &self.registry,
            rate,
            seed,
            self.provenance.clone(),
        )
        .map_err(|e| e.to_string())?;
        let live = LiveRecorder::new(self.history(recorder), self.registry.clone());
        let live = if self.boundary_data {
            live.with_boundary_data()
        } else {
            live
        };
        let device = device_name(&output);
        // ADR 0057: the project's dmx, osc and midi slots, bound by the Setup.
        let mut external = crate::external::External::open(
            &project,
            &plan,
            &setup,
            &mut runner,
            rate,
            crate::player::input_record_frames(rate, self.recording),
            &mut notes,
        );
        output.start(runner).map_err(|e| e.to_string())?;
        // ADR 0038 §9: a recording run records what its sources read.
        let mut records = crate::player::input_records(output.take_input_records(), &specs);
        records.extend(external.take_records().into_iter().map(|r| (r, None)));
        let live = live.with_inputs(records);
        let input = if first {
            None
        } else {
            open_input(&self.backend, &self.devices, &self.setup, rate, &mut notes)
        };
        let (input, input_channels) = match input {
            Some((input, channels)) => (Some(input), channels),
            None => (None, 0),
        };
        let watcher = match ProjectWatcher::new(dir) {
            Ok(watcher) => Some(watcher),
            Err(error) => {
                notes.push(format!("not watching {}: {error}", dir.display()));
                None
            }
        };
        let run = Run {
            output,
            input,
            controller,
            live,
            current: project,
            watcher,
            watched: Instant::now(),
            polled: Instant::now(),
            retry: None,
            file,
            rate,
            buffer,
            threads,
            width,
            input_channels,
            device,
            version: 0,
            failure_reported: false,
            muted: Vec::new(),
            muted_note: None,
            asleep: BTreeSet::new(),
            log_dropped: 0,
            log_lost: false,
            fault: None,
            scheduling: None,
            external,
        };
        Ok((run, notes))
    }

    /// The run's recorder: keeping the run's history (versions, commands,
    /// boundary records) only when the host records a session; otherwise
    /// the bookkeeping alone, which stays bounded however long it plays.
    pub(super) fn history(&self, recorder: SessionRecorder) -> SessionRecorder {
        if self.recording {
            recorder
        } else {
            recorder.without_history()
        }
    }

    /// A new run plays the file: no live edit is left in it (the unsaved
    /// controls' values are played again by [`Host::play_carried`]).
    pub(super) fn install(&mut self, mut run: Run) {
        self.unloaded = None;
        self.graph_playing = None;
        self.panel = Panel::new(&run.current, &self.registry);
        self.refresh_warnings();
        self.plan = run.current.plan(&self.registry).ok().map(|p| p.plan);
        self.rate = run.rate;
        run.version = run.controller.status().version;
        self.live.run_ended();
        self.auditions.clear();
        // Mutes a last poll left are the last run's, never this one's.
        self.muted.clear();
        self.run = Some(run);
    }

    /// Drains the Controller: reports and values (beside the recorder),
    /// meters, scopes, input meters; a new plan version is described again.
    pub(super) fn poll(&mut self) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        for said in run.external.poll() {
            if let Some(mode) = self.app.as_mut() {
                mode.message = Some(said.clone());
            }
            self.messages.push(said);
        }
        let mut observed = Observed {
            values: &mut self.live.values,
            reports: &mut self.reports,
            muted: &mut self.muted,
            sleeps: &mut self.sleeps,
        };
        let meters = &mut self.meters;
        run.controller
            .poll_with(&mut Both(&mut run.live, &mut observed), |m: &Meter| {
                meters.push(*m);
            });
        // A muted instance is silent for the rest of the run, while its
        // controls still show (and take) the values sent: say so, once each.
        // Signal.app shows them as long as the run lasts (`app.muted`).
        take_muted(&mut self.muted, run, self.plan.as_ref(), &mut self.messages);
        let blocks = &mut self.blocks;
        run.controller.poll_scopes(|b| blocks.push(*b));
        let snapshots = &mut self.snapshots;
        run.controller.poll_vectors(|s| snapshots.push(*s));
        if let Some(input) = run.input.as_mut() {
            let inputs = &mut self.inputs;
            input.meters().drain(|m| inputs.push(*m));
        }
        let status = run.controller.status();
        let swapped = status.version != run.version;
        run.version = status.version;
        // A dropped log record may have been a fault's.
        let dropped = status.log_overflows + status.engine_log_overflows;
        if dropped > run.log_dropped {
            run.log_dropped = dropped;
            if !run.log_lost {
                run.log_lost = true;
                run.muted_note = muted_message(&run.muted, true);
            }
        }
        // A swap that removed a muted instance, or gave its address another
        // type, brought a new, unfaulted one (`semantics.md` §14).
        if swapped && !run.muted.is_empty() {
            let plan = self.plan.as_ref();
            let before = run.muted.len();
            run.muted
                .retain(|m| plan.is_none_or(|plan| module_at(plan, &m.address) == m.module));
            if run.muted.len() != before {
                run.muted_note = muted_message(&run.muted, run.log_lost);
            }
        }
        // ADR 0044 §11: the voices asleep, pushed when they change; a swap
        // starts them over (its groups are reported within a few callbacks).
        let before = run.asleep.clone();
        if swapped {
            run.asleep.clear();
        }
        for (members, asleep) in self.sleeps.drain(..) {
            if asleep {
                run.asleep.insert(members);
            } else {
                run.asleep.remove(&members);
            }
        }
        if run.asleep != before {
            let push = json!({"type": "sleep", "asleep": run.asleep.iter().collect::<Vec<_>>()});
            self.broadcast(&push);
        }
        let Some(run) = self.run.as_mut() else {
            return;
        };
        if let Some(failure) = status.failure
            && !run.failure_reported
        {
            run.failure_reported = true;
            self.messages.push(failure.to_string());
            if let Some(mode) = self.app.as_mut() {
                mode.message = Some(failure.to_string());
            }
        }
        let mut bound = Vec::new();
        for (&sub, s) in &mut self.subs.by_id {
            if let Stream::Scope {
                slot, bound: was, ..
            } = &mut s.stream
            {
                let now = run.controller.scope_bound(*slot);
                if now != *was {
                    *was = now;
                    bound.push((s.client, sub, now, false));
                }
            }
            if let Stream::Vector {
                slot, bound: was, ..
            } = &mut s.stream
            {
                let now = run.controller.vector_bound(*slot);
                if now != *was {
                    *was = now;
                    bound.push((s.client, sub, now, true));
                }
            }
        }
        for (client, sub, now, vector) in bound {
            let kind = match (vector, now) {
                (true, true) => "vector.bound",
                (true, false) => "vector.unbound",
                (false, true) => "scope.bound",
                (false, false) => "scope.unbound",
            };
            let mut message = json!({"type": kind, "sub": sub});
            // Why a vector stream is unbound (M2.8-9): its port's width, or
            // its decimation off the port's ticks in the running plan.
            if vector && !now {
                let slot = self.subs.by_id.get(&sub).and_then(|s| match &s.stream {
                    Stream::Vector { slot, .. } => Some(*slot),
                    _ => None,
                });
                let reason = slot
                    .zip(self.run.as_ref())
                    .and_then(|(slot, run)| run.controller.vector_unbound(slot));
                if let Some(reason) = reason {
                    message = with(
                        message,
                        "reason",
                        json!(match reason {
                            VectorUnbound::Absent => "absent",
                            VectorUnbound::Decimation => "decimation",
                            VectorUnbound::Unverified => "unverified",
                        }),
                    );
                }
            }
            self.send_text(client, &message);
        }
        self.take_reports();
        self.take_meters();
        self.take_blocks();
        self.take_snapshots();
        if swapped {
            let describe = self.describe(false);
            self.broadcast(&describe);
            self.push_graph(true);
        }
    }

    /// The plan now running: a live port edit whose plan base changed (or
    /// whose port went) is dropped, the base being what the file now says.
    pub(super) fn replace_plan(&mut self, plan: Option<ExecutionPlan>) {
        let old = std::mem::replace(&mut self.plan, plan);
        let new = self.plan.as_ref();
        self.live.port_edits.retain(|port, _| {
            let after = plan_base(new, port);
            after.is_some()
                && after.map(f64::to_bits) == plan_base(old.as_ref(), port).map(f64::to_bits)
        });
    }
}
