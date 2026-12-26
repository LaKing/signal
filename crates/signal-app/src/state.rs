//! The app's state, without a window (ADR 0013): the Setup, the project
//! folder, the devices, and while playing the driver, its `Controller`, the
//! file watch and the meters. It takes [`Command`]s and gives [`View`]
//! snapshots; it holds no signal state. Its rules (the project's load, how a
//! run plays from the Setup, the status line, the meter labels, what opening
//! and exiting record) are `signal_ui::app`'s, which Signal.app's server
//! runs too (M2.8-4).
//!
//! Playing reuses what `signal play --watch` uses: the CoreAudio driver and
//! input capture of `signal-audio`, and `signal_project::live::reload` for
//! file edits, run here on the control thread. Nothing here runs on the
//! audio thread.
//!
//! Meters during an edit: `reload` polls the Controller into the session
//! recorder, which drops meters. The blocks the audio thread meters while
//! an edit is planned and its swap prepared (the time that takes depends on
//! the project) are therefore not seen here: a peak in that gap is missing
//! from the peak and its hold, the RMS window covers fewer blocks for a
//! while, and a clip in it may not latch the indicator. The status line's
//! clipped-sample count comes from the runner and still counts it.
//!
//! The parameter panel ([`crate::panel`]): a drag sends the value to the
//! running engine as a 5 ms ramp through the Controller; the release writes
//! it once into `project.toml` (`signal_project::write_parameter`) and gives
//! the running project the same edit, so the file watch's reload of the
//! written file finds nothing to apply.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use signal_audio::{DeviceInfo, Direction, Resolution, Scheduling, labels, resolve};
use signal_core::{Curve, EventPayload, Frame, PortAddress, Registry};
use signal_engine::{ControlSink, HangLine, LogLine, ParameterValue, Report, SentCommand, Stamp};
use signal_output::{Controller, Meter};
use signal_project::Project;
use signal_project::live::{ProjectWatcher, ReloadError, WATCH_INTERVAL_MS, reload};
use signal_project::session::{Edit, LiveRecorder};
use signal_ui::app::{self, load};

use crate::meter::{ChannelMeter, Reading};
use crate::panel::{InstanceView, Panel, Written, after_write, ramp_frames, write_project};
use crate::setup::{DeviceEntry, GpuDevices, Setup, SetupFile, Window};
pub use signal_ui::app::Status;
pub use signal_ui::player::{Backend, Interface, Selection};
use signal_ui::player::{Input, Output};

/// What the window asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// Opens the project folder (stopping playback).
    OpenProject(PathBuf),
    /// Lists the devices again (refused while playing).
    RefreshDevices,
    /// Takes the interface settings into the Setup and saves it; while
    /// playing, stops and starts again from frame 0 with them.
    Apply(Box<Interface>),
    /// Starts playing the project.
    Play,
    /// Stops playing.
    Stop,
    /// Clears a meter's clip indicator.
    ClearClip {
        /// An input meter (else an output meter).
        input: bool,
        /// The channel (from 0).
        channel: usize,
    },
    /// Stops, records the window's size (if known) and saves the Setup.
    Exit(Option<Window>),
    /// A parameter's slider moved: while playing, the value is sent as a
    /// ramp of [`RAMP_MS`](crate::panel::RAMP_MS). Clamped to its range.
    Drag {
        /// The top-level instance.
        instance: String,
        /// Its parameter (for a composite, an exported one).
        parameter: String,
        /// The new base.
        value: f64,
    },
    /// The slider was released: the dragged value is written to
    /// `project.toml`, once.
    Release {
        /// The top-level instance.
        instance: String,
        /// Its parameter.
        parameter: String,
    },
    /// Resets a parameter to its default: sent as a ramp while playing, and
    /// its key removed from `project.toml`.
    Reset {
        /// The top-level instance.
        instance: String,
        /// Its parameter.
        parameter: String,
    },
}

/// One meter as the window shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct MeterView {
    /// `out 1 → 3`, `in 2`.
    pub label: String,
    /// Its reading.
    pub reading: Reading,
}

/// The compute inventory for the dialog (M2.7-2): read on the control
/// thread; listing GPU adapters creates no device. Signal.app's server
/// gives the same lines to the interface setup page.
pub fn compute_lines(gpu_devices: &GpuDevices) -> Vec<String> {
    let (levels, source) = signal_engine::cpu_levels();
    let mut lines = signal_engine::cpu_lines(&levels, source);
    lines.extend(signal_gpu::inventory().lines());
    lines.push(format!(
        "GPU devices for GPU-backed modules (Setup gpu_devices): {}",
        gpu_devices.describe()
    ));
    lines
}

/// A device list for the dialog.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceList {
    /// Every device.
    pub devices: Vec<DeviceInfo>,
    /// The output devices as (index, label), same-named ones told apart.
    pub outputs: Vec<(usize, String)>,
    /// The input devices as (index, label).
    pub inputs: Vec<(usize, String)>,
    /// Why there is no list.
    pub error: Option<String>,
    /// The compute devices, read-only (M2.7-2): the CPU's performance levels
    /// and every GPU adapter, as `signal devices --compute` lists them, and
    /// the Setup's `gpu_devices`.
    pub compute: Vec<String>,
}

/// A snapshot of the state, for the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// The Setup file.
    pub setup_path: String,
    /// The Setup.
    pub setup: Option<Setup>,
    /// What the Setup file had wrong when read.
    pub setup_problems: Vec<String>,
    /// The project folder.
    pub project: String,
    /// The project's sample rate, once it loaded.
    pub sample_rate: Option<u32>,
    /// Its diagnostics when it does not load.
    pub diagnostics: Vec<String>,
    /// The devices.
    pub devices: DeviceList,
    /// Where the saved output is in the list (`None` without one).
    pub output: Option<Resolution>,
    /// Where the saved input is in the list.
    pub input: Option<Resolution>,
    /// Whether it plays.
    pub playing: bool,
    /// The status line (of the last run once stopped).
    pub status: Option<Status>,
    /// The last file-watch outcome, and whether it was an error.
    pub reload: Option<(String, bool)>,
    /// Notes on the run: the channel map, the input.
    pub notes: Vec<String>,
    /// The last refusal or notice.
    pub message: Option<String>,
    /// The output meters.
    pub outputs: Vec<MeterView>,
    /// The input meters.
    pub inputs: Vec<MeterView>,
    /// The parameter panel: the top-level instances and their parameters.
    pub panel: Vec<InstanceView>,
    /// Files the panel has written since the app started.
    pub writes: u64,
}

struct Playing {
    output: Output,
    controller: Controller,
    live: LiveRecorder,
    watcher: Option<ProjectWatcher>,
    watched: Instant,
    /// The last reload was refused or could not read the folder: it is tried
    /// again every watch interval, without waiting for another change, until
    /// one succeeds (the watch has already taken the change it saw).
    retry: bool,
    dir: PathBuf,
    current: Project,
    input: Option<Input>,
    rate: u32,
    buffer: u32,
    outputs: Vec<(String, ChannelMeter)>,
    inputs: Vec<(String, ChannelMeter)>,
    /// The last base and effective value the runner reported per parameter.
    values: BTreeMap<PortAddress, ParameterValue>,
    /// How the worker threads were scheduled at the start.
    scheduling: Scheduling,
    /// The engine's failure has been reported (it is reported once).
    failure_reported: bool,
}

/// Feeds the recorder and the parameter values from one Controller poll.
struct Sink<'a> {
    live: &'a mut LiveRecorder,
    values: &'a mut BTreeMap<PortAddress, ParameterValue>,
}

/// One Controller poll: the recorder, the parameter values, and the audio
/// adapter's output meters (ADR 0022).
fn poll(playing: &mut Playing) {
    let meters = &mut playing.outputs;
    playing.controller.poll_with(
        &mut Sink {
            live: &mut playing.live,
            values: &mut playing.values,
        },
        |meter: &Meter| {
            if let Some((_, channel)) = meters.get_mut(meter.channel) {
                channel.push(meter);
            }
        },
    );
}

impl ControlSink for Sink<'_> {
    fn report(&mut self, report: &Report, command: &SentCommand) {
        self.live.report(report, command);
    }
    fn log(&mut self, line: LogLine<'_>) {
        self.live.log(line);
    }
    fn parameter(&mut self, port: &PortAddress, value: ParameterValue) {
        match self.values.get_mut(port) {
            Some(known) => *known = value,
            None => {
                self.values.insert(port.clone(), value);
            }
        }
    }
    fn frontier(&mut self, next_frame: Frame) {
        self.live.frontier(next_frame);
    }
    /// A hung callback (M2.7-9): a diagnosis on stderr, not recorded.
    fn hang(&mut self, line: HangLine<'_>) {
        let running: Vec<String> = line.running.iter().map(ToString::to_string).collect();
        eprintln!(
            "signal-app: hang: callback {} has not returned after {:.1} ms; still running: {}",
            line.callback,
            line.waited.as_secs_f64() * 1e3,
            running.join(", ")
        );
    }
}

/// The app's state.
pub struct AppState {
    registry: Registry,
    backend: Backend,
    setup_path: PathBuf,
    setup: Setup,
    setup_problems: Vec<String>,
    /// What the Setup file held that a save must keep (review 2026-11-01).
    setup_file: SetupFile,
    project_dir: String,
    sample_rate: Option<u32>,
    diagnostics: Vec<String>,
    devices: DeviceList,
    playing: Option<Playing>,
    status: Option<Status>,
    reload_status: Option<(String, bool)>,
    notes: Vec<String>,
    message: Option<String>,
    panel: Panel,
    writes: u64,
}

impl AppState {
    /// The state for the Setup at `setup_path` (read now; its problems are
    /// shown), opening `project` or else the Setup's last project.
    pub fn new(setup_path: PathBuf, project: Option<PathBuf>, backend: Backend) -> AppState {
        let (setup, setup_problems, setup_file) = SetupFile::load(&setup_path);
        let mut registry = Registry::new();
        if let Err(error) = signal_std::register(&mut registry) {
            eprintln!("signal-app: the standard modules did not register: {error}");
        }
        let mut state = AppState {
            registry,
            backend,
            setup_path,
            setup,
            setup_problems,
            setup_file,
            project_dir: String::new(),
            sample_rate: None,
            diagnostics: Vec::new(),
            devices: DeviceList::default(),
            playing: None,
            status: None,
            reload_status: None,
            notes: Vec::new(),
            message: None,
            panel: Panel::default(),
            writes: 0,
        };
        state.list_devices();
        if let Some(dir) = app::initial_project(project, &state.setup) {
            state.open(&dir);
            // Saved with the next change to the Setup.
            app::opened(&mut state.setup, dir);
        }
        state
    }

    /// The Setup in force.
    pub fn setup(&self) -> &Setup {
        &self.setup
    }

    /// Whether it plays.
    pub fn is_playing(&self) -> bool {
        self.playing.is_some()
    }

    /// Carries out `command`.
    pub fn apply(&mut self, command: Command) {
        self.message = None;
        match command {
            Command::OpenProject(dir) => {
                self.stop();
                self.open(&dir);
                app::opened(&mut self.setup, dir);
                self.save();
            }
            Command::RefreshDevices => {
                if self.playing.is_some() {
                    self.message = Some(app::REFRESH_WHILE_PLAYING.to_owned());
                } else {
                    self.list_devices();
                }
            }
            Command::Apply(interface) => {
                interface.apply(&mut self.setup);
                self.save();
                if self.playing.is_some() {
                    self.stop();
                    self.play();
                    if self.playing.is_some() {
                        self.message = Some("applied; playing again from frame 0".to_owned());
                    }
                }
            }
            Command::Play => {
                if self.playing.is_none() {
                    self.play();
                }
            }
            Command::Stop => {
                if self.playing.is_some() {
                    self.stop();
                    self.list_devices();
                }
            }
            Command::ClearClip { input, channel } => {
                if let Some(playing) = self.playing.as_mut() {
                    let meters = if input {
                        &mut playing.inputs
                    } else {
                        &mut playing.outputs
                    };
                    if let Some((_, meter)) = meters.get_mut(channel) {
                        meter.clear_clip();
                    }
                }
            }
            Command::Exit(window) => {
                self.stop();
                app::exit(&mut self.setup, window);
                self.save();
            }
            Command::Drag {
                instance,
                parameter,
                value,
            } => self.drag(&instance, &parameter, value),
            Command::Release {
                instance,
                parameter,
            } => {
                if let Some((value, sent)) = self.panel.release(&instance, &parameter) {
                    self.write_back(&instance, &parameter, Some(value), sent);
                }
            }
            Command::Reset {
                instance,
                parameter,
            } => {
                match self.panel.target(&instance, &parameter) {
                    Some(target) => {
                        // Each port back to its own default: an export's
                        // targets can have different ones. Its send is the
                        // latest, so it alone says what the ports hold.
                        let sends = target.ports.iter().cloned().zip(target.defaults);
                        let sent = self.send_ramps(sends.collect());
                        self.panel.release(&instance, &parameter);
                        self.write_back(&instance, &parameter, None, sent);
                    }
                    None => self.not_editable(&instance, &parameter),
                }
            }
        }
    }

    /// One control step: drains the runner's reports and meters and the
    /// input meters, and every 100 ms applies changed project files.
    pub fn tick(&mut self) {
        let Some(playing) = self.playing.as_mut() else {
            return;
        };
        poll(playing);
        if let Some(input) = playing.input.as_mut() {
            let meters = &mut playing.inputs;
            input.meters().drain(|meter| {
                if let Some((_, channel)) = meters.get_mut(meter.channel) {
                    channel.push(meter);
                }
            });
        }
        if playing.watched.elapsed() >= Duration::from_millis(WATCH_INTERVAL_MS) {
            playing.watched = Instant::now();
            let changed = match playing.watcher.as_mut().map(ProjectWatcher::poll) {
                Some(Ok(changed)) => changed,
                Some(Err(error)) => {
                    self.reload_status = Some((format!("watch: {error}"), true));
                    false
                }
                None => false,
            };
            if changed || playing.retry {
                playing.retry = false;
                self.reload_status = Some(
                    match reload(
                        &mut playing.controller,
                        &mut playing.live,
                        &mut playing.current,
                        &playing.dir,
                        &self.registry,
                    ) {
                        Ok(applied) => {
                            self.panel
                                .replace(Panel::new(&playing.current, &self.registry));
                            (applied.to_string(), false)
                        }
                        Err(ReloadError::Invalid(diagnostics)) => (
                            format!(
                                "{}; keeping the last good version",
                                diagnostics
                                    .last()
                                    .map(ToString::to_string)
                                    .unwrap_or_default()
                            ),
                            true,
                        ),
                        Err(ReloadError::Failed(message)) => {
                            playing.retry = true;
                            (
                                format!("{message}; keeping the last good version, retrying"),
                                true,
                            )
                        }
                    },
                );
            }
        }
        // The engine stopped (docs/semantics.md §14): it plays silence from
        // then on, so say why, once.
        if let Some(failure) = playing.controller.status().failure
            && !playing.failure_reported
        {
            playing.failure_reported = true;
            eprintln!("signal: {failure}");
            self.message = Some(failure.to_string());
        }
        self.status = Some(status_of(playing));
    }

    /// The snapshot the window draws.
    pub fn view(&self) -> View {
        let resolution = |entry: &Option<DeviceEntry>, direction| {
            entry
                .as_ref()
                .map(|e| resolve(&self.devices.devices, direction, &e.to_ref()))
        };
        let meters = |list: &[(String, ChannelMeter)]| {
            list.iter()
                .map(|(label, meter)| MeterView {
                    label: label.clone(),
                    reading: meter.reading(),
                })
                .collect()
        };
        View {
            setup_path: self.setup_path.display().to_string(),
            setup: Some(self.setup.clone()),
            setup_problems: self.setup_problems.clone(),
            project: self.project_dir.clone(),
            sample_rate: self.sample_rate,
            diagnostics: self.diagnostics.clone(),
            devices: self.devices.clone(),
            output: resolution(&self.setup.output, Direction::Output),
            input: resolution(&self.setup.input, Direction::Input),
            playing: self.playing.is_some(),
            status: self.status,
            reload: self.reload_status.clone(),
            notes: self.notes.clone(),
            message: self.message.clone(),
            outputs: self
                .playing
                .as_ref()
                .map_or_else(Vec::new, |p| meters(&p.outputs)),
            inputs: self
                .playing
                .as_ref()
                .map_or_else(Vec::new, |p| meters(&p.inputs)),
            panel: match &self.playing {
                Some(playing) => self.panel.view(&playing.values),
                None => self.panel.view(&BTreeMap::new()),
            },
            writes: self.writes,
        }
    }

    /// The commands the running engine applied so far, as the session
    /// records them (empty when stopped).
    pub fn edits(&self) -> Vec<Edit> {
        self.playing
            .as_ref()
            .map_or_else(Vec::new, |p| p.live.recorder().edits())
    }

    /// Null backend only: runs `frames` frames through the null driver.
    pub fn run_null(&mut self, frames: u64) -> Result<(), String> {
        match self.playing.as_mut().map(|p| &mut p.output) {
            Some(Output::Null(driver, _)) => driver.run(frames, || {}).map_err(|e| e.to_string()),
            _ => Err("not playing on the null driver".to_owned()),
        }
    }

    /// Null backend only: one input callback of `data` (interleaved frames
    /// of the input's channels), through the input callback body.
    pub fn push_input(&mut self, data: &[f32]) -> Result<(), String> {
        match self.playing.as_mut().and_then(|p| p.input.as_mut()) {
            Some(input) => input.push(data),
            None => Err("no null input is playing".to_owned()),
        }
    }

    fn save(&mut self) {
        match self.setup_file.save(&mut self.setup) {
            Ok(kept) if kept.is_empty() => {}
            Ok(kept) => {
                let kept: Vec<_> = kept.iter().map(|k| k.display().to_string()).collect();
                self.message = Some(format!(
                    "{} did not read wholly; it was kept as {} before the Setup was saved",
                    self.setup_path.display(),
                    kept.join(" and ")
                ));
            }
            Err(message) => self.message = Some(message),
        }
    }

    fn list_devices(&mut self) {
        let listed = match &self.backend {
            Backend::CoreAudio => signal_audio::devices(),
            Backend::Null(devices) => Ok(devices.clone()),
        };
        self.devices = match listed {
            Ok(devices) => DeviceList {
                outputs: labels(&devices, Direction::Output),
                inputs: labels(&devices, Direction::Input),
                devices,
                error: None,
                compute: Vec::new(),
            },
            Err(error) => DeviceList {
                error: Some(error.to_string()),
                ..DeviceList::default()
            },
        };
        self.devices.compute = compute_lines(&self.setup.gpu_devices);
    }

    /// Loads the project at `dir` for its rate and diagnostics.
    fn open(&mut self, dir: &Path) {
        self.project_dir = dir.display().to_string();
        self.reload_status = None;
        match load(dir, &self.registry) {
            Ok((project, _, _)) => {
                self.sample_rate = Some(project.sample_rate);
                self.diagnostics.clear();
                self.panel = Panel::new(&project, &self.registry);
            }
            Err(diagnostics) => {
                self.sample_rate = None;
                self.diagnostics = diagnostics;
                self.panel = Panel::default();
            }
        }
    }

    fn not_editable(&mut self, instance: &str, parameter: &str) {
        self.refuse(format!(
            "{instance}.{parameter} is not editable here: only the parameters of a top-level \
             instance are (a parameter inside a composite is set in the composite's file)"
        ));
    }

    /// A slider moved: the value is held as the drag's and, while playing,
    /// sent.
    fn drag(&mut self, instance: &str, parameter: &str, value: f64) {
        let Some(target) = self.panel.target(instance, parameter) else {
            return self.not_editable(instance, parameter);
        };
        if !value.is_finite() {
            return self.refuse(format!("{instance}.{parameter}: the value must be finite"));
        }
        let value = value.clamp(target.min, target.max);
        let sent = self.send_ramps(target.ports.into_iter().map(|p| (p, value)).collect());
        self.panel.drag(instance, parameter, value, sent);
    }

    /// While playing, moves each port to its value over the ramp, stamped by
    /// default. Whether the Controller took every one (true when stopped:
    /// there is nothing to send).
    fn send_ramps(&mut self, sends: Vec<(PortAddress, f64)>) -> bool {
        let Some(playing) = self.playing.as_mut() else {
            return true;
        };
        let frames = ramp_frames(playing.rate);
        for (port, to) in sends {
            let payload = EventPayload::Ramp {
                to,
                frames,
                curve: Curve::Linear,
            };
            if let Err(error) = playing
                .controller
                .send_event(port.clone(), payload, Stamp::Default)
            {
                self.message = Some(format!(
                    "{port}: {error}; the value is applied when the written file is reloaded"
                ));
                return false;
            }
        }
        true
    }

    /// Writes `value` (`None`: the default, by removing the key) into
    /// `project.toml`. When the last send reached every port (`sent`), the
    /// running project takes the same edit, so the watch's reload of the
    /// written file finds nothing to apply. When the Controller refused it
    /// for some port, the ports may hold anything sent before, so the running
    /// project takes a value no port has in the file
    /// ([`Target::unlike`](crate::panel::Target::unlike)): that reload's
    /// diff then sends every port the file's value.
    fn write_back(&mut self, instance: &str, parameter: &str, value: Option<f64>, sent: bool) {
        let Some(target) = self.panel.target(instance, parameter) else {
            return self.not_editable(instance, parameter);
        };
        let order: Vec<&str> = target.order.iter().map(String::as_str).collect();
        let dir = PathBuf::from(&self.project_dir);
        if let Err(error) = write_project(&dir, instance, parameter, value, &order) {
            return self.refuse(error.to_string());
        }
        self.writes += 1;
        let current = self.playing.as_mut().map(|p| &mut p.current);
        match after_write(
            current,
            &dir,
            &target,
            instance,
            parameter,
            value,
            sent,
            &self.registry,
        ) {
            Written::Taken(panel) | Written::Stopped(Ok((panel, _))) => self.panel.replace(panel),
            Written::Refused(panel, error) => {
                self.panel.replace(panel);
                self.message = Some(format!(
                    "{instance}.{parameter}: the running project could not take the refused \
                     value ({error}); the next reload applies what differs from the file"
                ));
            }
            Written::NotTaken(error) => {
                self.message = Some(format!(
                    "{instance}.{parameter} was written, but the running project could not \
                     take it ({error}); the next reload applies the file"
                ));
            }
            Written::Stopped(Err(diagnostics)) => self.diagnostics = diagnostics,
        }
    }

    fn refuse(&mut self, message: String) {
        self.message = Some(message);
    }

    fn play(&mut self) {
        self.notes.clear();
        let dir = PathBuf::from(&self.project_dir);
        if self.project_dir.is_empty() {
            return self.refuse("open a project folder first".to_owned());
        }
        let (project, plan, width) = match load(&dir, &self.registry) {
            Ok(loaded) => loaded,
            Err(diagnostics) => {
                self.diagnostics = diagnostics;
                return self.refuse("the project does not load".to_owned());
            }
        };
        self.diagnostics.clear();
        self.sample_rate = Some(project.sample_rate);
        self.panel.replace(Panel::new(&project, &self.registry));
        let mut notes = Vec::new();
        let started = app::start(
            &self.backend,
            &self.devices.devices,
            &self.setup,
            &self.registry,
            &project,
            plan,
            width,
            false,
            &mut notes,
        );
        self.notes.extend(notes);
        let app::Started {
            output,
            controller,
            recorder,
            input,
            rate,
            buffer,
            scheduling,
            ..
        } = match started {
            Ok(started) => started,
            Err(error) => return self.refuse(error),
        };
        let outputs: Vec<(String, ChannelMeter)> = (0..width)
            .map(|sink| {
                let label = app::meter_label(sink, output.target(sink));
                (label, ChannelMeter::new(rate))
            })
            .collect();
        let inputs = input.as_ref().map_or(0, |(_, channels)| *channels);
        let watcher = match ProjectWatcher::new(&dir) {
            Ok(watcher) => Some(watcher),
            Err(error) => {
                self.reload_status = Some((format!("not watching: {error}"), true));
                None
            }
        };
        self.reload_status = watcher
            .as_ref()
            .map(|_| ("watching for edits".to_owned(), false));
        let playing = Playing {
            output,
            controller,
            live: LiveRecorder::new(recorder, self.registry.clone()),
            watcher,
            watched: Instant::now(),
            retry: false,
            dir,
            current: project,
            input: input.map(|(input, _)| input),
            rate,
            buffer,
            outputs,
            inputs: (0..inputs)
                .map(|channel| (format!("in {}", channel + 1), ChannelMeter::new(rate)))
                .collect(),
            values: BTreeMap::new(),
            scheduling,
            failure_reported: false,
        };
        self.status = Some(status_of(&playing));
        self.playing = Some(playing);
    }

    fn stop(&mut self) {
        let Some(mut playing) = self.playing.take() else {
            return;
        };
        let stopped = playing.output.stop();
        if let Err(error) = &stopped {
            self.message = Some(format!("stopping: {error}"));
        }
        poll(&mut playing);
        let mut status = status_of(&playing);
        if let Ok(Some(runner)) = stopped {
            status.frame = runner.status().next_frame.0;
            status.clipped = runner.clipped();
            status.elapsed = status.frame as f64 / f64::from(playing.rate);
        }
        self.status = Some(status);
        // The streams, the Runner and the input are dropped here, on the
        // control thread.
    }
}

fn status_of(playing: &Playing) -> Status {
    app::status(
        &playing.controller,
        &playing.output,
        playing.input.as_ref(),
        playing.rate,
        playing.buffer,
        &playing.scheduling,
    )
}
