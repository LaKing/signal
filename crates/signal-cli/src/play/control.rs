//! Edits and recordings of a run.

use std::path::Path;
use std::time::{Duration, Instant};

use signal_core::{Frame, Registry};
use signal_engine::{
    BoundaryLine, ControlSink, FaultReason, HangLine, LogLine, Report, RunnerStatus, SentCommand,
};
use signal_output::Controller;
use signal_project::Project;
use signal_project::live::{ProjectWatcher, ReloadError, WATCH_INTERVAL_MS, reload};
use signal_project::session::LiveRecorder;

use crate::gpu::Gpu;

/// The watch's counts.
#[derive(Default)]
pub(super) struct Edits {
    pub(super) sets: usize,
    pub(super) swaps: usize,
    pub(super) errors: usize,
}

/// The control thread's state between callbacks: the Controller, the
/// recorder, and the file watch.
/// The live recorder's poll, and a hung callback (M2.7-9) on stderr: it is
/// a diagnosis, not part of the recording.
pub(super) struct Recording<'a>(pub(super) &'a mut LiveRecorder);

impl ControlSink for Recording<'_> {
    fn report(&mut self, report: &Report, command: &SentCommand) {
        self.0.report(report, command);
    }
    /// A fault mutes its instance for the rest of the run (`docs/semantics.md`
    /// §7): said, as Signal.app does, not left to the ear. A late result
    /// silences one block only, and is counted at the end.
    fn log(&mut self, line: LogLine<'_>) {
        if let LogLine::Fault {
            frame,
            address,
            port,
            reason,
            ..
        } = line
            && reason != FaultReason::LateResult
        {
            let at = port.map_or_else(|| address.to_string(), ToString::to_string);
            let why = serde_json::to_value(reason).unwrap_or_default();
            eprintln!(
                "signal: fault: {at} is muted from frame {} on ({})",
                frame.0,
                why.as_str().unwrap_or("unknown")
            );
        }
    }
    fn status(&mut self, status: &RunnerStatus) {
        self.0.status(status);
    }
    fn boundary(&mut self, line: BoundaryLine<'_>) {
        self.0.boundary(line);
    }
    fn hang(&mut self, line: HangLine<'_>) {
        let running: Vec<String> = line.running.iter().map(ToString::to_string).collect();
        eprintln!(
            "signal: hang: callback {} has not returned after {:.1} ms; still running: {}",
            line.callback,
            line.waited.as_secs_f64() * 1e3,
            if running.is_empty() {
                "no primitive call".to_owned()
            } else {
                running.join(", ")
            }
        );
    }
    fn frontier(&mut self, next_frame: Frame) {
        self.0.frontier(next_frame);
    }
}

pub(super) struct Control<'a> {
    pub(super) controller: Controller,
    pub(super) live: LiveRecorder,
    pub(super) registry: &'a Registry,
    /// The GPU devices, for the placement's warnings after a watched edit.
    pub(super) gpu: &'a Gpu,
    pub(super) dir: &'a Path,
    pub(super) watch: Option<(ProjectWatcher, Instant)>,
    pub(super) current: Project,
    /// The rate the run plays at (ADR 0036: the device's with CoreAudio).
    pub(super) rate: u32,
    pub(super) edits: Edits,
    /// ADR 0057 §2: the data sinks' frames and their Art-Net sender.
    pub(super) artnet: Option<(signal_output::DataFrames, signal_output::ArtNetSender)>,
    /// ADR 0057 §1: the OSC listeners (kept for the run) and the control
    /// sides' records, taken into the session when the run starts.
    /// ADR 0057 §3: with them, the MIDI feeds, kept for the run.
    pub(super) osc: (
        Vec<signal_output::osc::OscListener>,
        Vec<signal_output::inputs::InputRecord>,
        Vec<signal_audio::midi_in::MidiFeed>,
    ),
}

impl Control<'_> {
    /// Drains the runner's reports, and applies file changes every 100 ms.
    pub(super) fn step(&mut self) {
        self.controller.poll(&mut Recording(&mut self.live));
        if let Some((rx, sender)) = self.artnet.as_mut() {
            sender.drain(rx);
            if let Some(failure) = sender.take_failure() {
                eprintln!("signal: {failure}");
            }
        }
        for notice in self.osc.2.iter().flat_map(|feed| feed.notices()) {
            eprintln!("signal: {notice}");
        }
        let Some((watcher, last)) = self.watch.as_mut() else {
            return;
        };
        if last.elapsed() < Duration::from_millis(WATCH_INTERVAL_MS) {
            return;
        }
        *last = Instant::now();
        match watcher.poll() {
            Ok(true) => self.reload(),
            Ok(false) => {}
            Err(error) => eprintln!("signal: watch: {}: {error}", self.dir.display()),
        }
    }

    /// Loads the changed project and sends the edit; on any error prints it
    /// and keeps the last good version playing.
    fn reload(&mut self) {
        match reload(
            &mut self.controller,
            &mut self.live,
            &mut self.current,
            self.dir,
            self.registry,
        ) {
            Ok(applied) => {
                self.edits.sets += applied.sets;
                if applied.swap.is_some() {
                    self.edits.swaps += 1;
                }
                eprintln!("signal: watch: {applied}");
                for warning in self.gpu.placement_warnings() {
                    eprintln!("signal: {warning}");
                }
            }
            Err(ReloadError::Invalid(diagnostics)) => {
                self.edits.errors += 1;
                for diagnostic in diagnostics {
                    eprintln!("{diagnostic}");
                }
                eprintln!("signal: watch: keeping the last good version");
            }
            Err(ReloadError::Failed(message)) => {
                self.edits.errors += 1;
                eprintln!("signal: watch: {message}; keeping the last good version");
            }
        }
    }
}
