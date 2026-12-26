//! `signal play`: run a project in real time through CoreAudio (or the null
//! driver), optionally applying file edits live (`--watch`) and recording the
//! session; print statistics at the end. Sessions, the diff and the file
//! watch are `signal-project`'s; the driver is `signal-audio`'s.

use serde_json::json;
use signal_audio::{
    BufferRequest, CallbackStats, CaptureSideSpec, CaptureSpec, CaptureStatus, Demotions,
    DeviceSelector, JoinPlan, Scheduling, SecondarySpec, SecondaryStatus, StatsSnapshot, live_rate,
    output_period, rate_notice, rt_thread,
};
use signal_core::Registry;
use signal_engine::ControlSink;
use signal_engine::{RealtimeConfig, RtOptions, RunnerStatus, Spread, WakeStats};
use signal_output::Driver;
use signal_output::{
    NullDriver, Placement, RoleBinding, Runner, SoundSystem, realtime_routed, route,
};
use signal_project::live::ProjectWatcher;
use signal_project::session::{LiveRecorder, SessionError, SessionRecorder, sink_of};
use signal_project::{LoadError, Project, provenance};
use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::gpu::{Gpu, uses_gpu};
use crate::render::located;
use crate::stop::Stopper;
use crate::{Failure, print_stdout};

mod args;
mod control;
mod device;

pub(crate) use args::{DriverKind, PlayArgs, parse_computation, parse_policy};
use control::{Control, Edits, Recording};
use device::{capture_line, play_device, report_scheduling, secondary_line};

/// What the run left behind, for the statistics.
struct Ended {
    status: RunnerStatus,
    /// The audio adapter's counts (ADR 0022): samples clipped, meters
    /// dropped.
    clipped: u64,
    meter_overflows: u64,
    stats: StatsSnapshot,
    /// The device channels played (the sink's width with the null driver).
    device_channels: usize,
    /// How the worker threads were scheduled.
    scheduling: Scheduling,
    audio: Option<Vec<f32>>,
    /// What idle workers blocked on (`ScheduleStats::waiter`).
    waiter: &'static str,
    /// The wake-up trace, with `--rt-trace` and workers.
    wake: Option<WakeStats>,
    /// Sampled demotions of the real-time workers (CoreAudio only).
    demotions: Demotions,
    /// Why the audio system stopped the stream (its rate changed, it went
    /// away), if it did: the command fails with it.
    fault: Option<String>,
    /// How the device was joined (ADR 0036; CoreAudio only): whether it ran
    /// for another app, and the frames per callback it ran at.
    joined: Option<JoinPlan>,
    /// The secondary devices as the run ended (ADR 0052; CoreAudio only).
    secondaries: Vec<SecondaryStatus>,
    /// The input devices as the run ended (ADR 0038 §8; CoreAudio only).
    captures: Vec<CaptureStatus>,
}

/// A distribution in µs, for the JSON.
fn spread_json(spread: &Spread) -> serde_json::Value {
    let us = |ns: u64| (ns as f64 / 100.0).round() / 10.0;
    json!({
        "count": spread.count,
        "median_us": us(spread.median_ns),
        "p99_us": us(spread.p99_ns),
        "max_us": us(spread.max_ns),
    })
}

/// The wake-up trace for the JSON: flat keys first (what
/// `scripts/rt-matrix.sh` reads), then the per-worker latencies.
pub(crate) fn wake_json(wake: &WakeStats) -> serde_json::Value {
    let us = |ns: u64| (ns as f64 / 100.0).round() / 10.0;
    let ms = |ns: u64| (ns as f64 / 1e5).round() / 10.0;
    json!({
        "callbacks": wake.callbacks,
        "callbacks_without_join": wake.callbacks_without_join,
        "wakes_signalled": wake.wakes_signalled,
        "wakes_observed": wake.wakes_observed,
        "wake_median_us": us(wake.wake.median_ns),
        "wake_p99_us": us(wake.wake.p99_ns),
        "wake_max_us": us(wake.wake.max_ns),
        "first_join_median_us": us(wake.first_join.median_ns),
        "first_join_p99_us": us(wake.first_join.p99_ns),
        "last_join_median_us": us(wake.last_join.median_ns),
        "last_join_p99_us": us(wake.last_join.p99_ns),
        "last_join_max_us": us(wake.last_join.max_ns),
        "slowest_task_median_us": us(wake.slowest_task.median_ns),
        "slowest_task_p99_us": us(wake.slowest_task.p99_ns),
        "per_worker": wake.per_worker.iter().map(spread_json).collect::<Vec<_>>(),
        "worker_budget": wake.worker_budget,
        "worker_task_ms": ms(wake.worker_task_ns),
        "job_ms": wake.job_ns.iter().copied().map(ms).collect::<Vec<_>>(),
        "spin_ms": wake.spin_ns.iter().copied().map(ms).collect::<Vec<_>>(),
        "parks": wake.parks,
    })
}

/// The options that do not go together, or are out of range (`play` and
/// `ui`).
pub(crate) fn check(args: &PlayArgs) -> Result<(), Failure> {
    let null = args.driver == DriverKind::Null;
    if !null && (args.fast || args.record_audio.is_some()) {
        return Err(Failure::Usage(
            "--fast and --record-audio need --driver null".to_owned(),
        ));
    }
    if args.record_boundary_data && args.record_session.is_none() {
        return Err(Failure::Usage(
            "--record-boundary-data needs --record-session".to_owned(),
        ));
    }
    if let Some(seconds) = args.seconds
        && !(seconds.is_finite() && seconds > 0.0)
    {
        return Err(Failure::Usage(format!(
            "--seconds must be a positive number, not {seconds}"
        )));
    }
    if let Some(dir) = &args.record_session {
        if fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some()) {
            return Err(Failure::Usage(format!(
                "{} is not empty; a session is written into a new directory",
                dir.display()
            )));
        }
        // The review of 99b764b: known to fail at the end, said before the
        // run instead of after it.
        if fs::symlink_metadata(dir).is_ok_and(|m| !m.is_dir()) {
            return Err(Failure::Usage(format!(
                "{} exists and is not a directory; a session is written into a new directory",
                dir.display()
            )));
        }
    }
    if let Some(path) = &args.record_audio {
        if path.is_dir() {
            return Err(Failure::Usage(format!(
                "--record-audio {} is a directory, not a WAV file's path",
                path.display()
            )));
        }
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
        if parent.is_some_and(|p| !p.is_dir()) {
            return Err(Failure::Usage(format!(
                "--record-audio {}: its folder does not exist",
                path.display()
            )));
        }
        if args
            .record_session
            .as_ref()
            .is_some_and(|dir| path.starts_with(dir))
        {
            return Err(Failure::Usage(
                "--record-audio is written outside the --record-session directory".to_owned(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn run(
    args: &PlayArgs,
    registry: &Registry,
    setup: Option<&Path>,
    json: bool,
) -> Result<(), Failure> {
    check(args)?;
    let null = args.driver == DriverKind::Null;
    // A .signal file plays from a temporary folder, kept until the end.
    let opened = crate::files::project_arg(&args.project)?;
    let (dir, shown) = (opened.dir(), opened.shown());
    if args.watch {
        crate::files::temporary_note(&opened);
    }
    let project = Project::load(dir).map_err(|error| match error {
        LoadError::Invalid(diagnostics) => Failure::Invalid(located(shown, diagnostics)),
        error @ LoadError::Io { .. } => Failure::Io(error.to_string()),
    })?;
    let mut plan = project
        .plan(registry)
        .map_err(|diagnostics| Failure::Invalid(located(shown, diagnostics)))?
        .plan;
    plan.version = 0;
    // M2.7-2: GPU-backed instances on this machine's devices (also for
    // ones a watched edit adds); kept until the runner and the controller
    // are gone, so the pool is never dropped on the audio thread.
    let mut gpu = Gpu::new(
        registry,
        uses_gpu(&plan) || args.watch,
        project.gpu_pins(&plan),
        setup,
    );
    for warning in gpu.warnings() {
        eprintln!("signal: {warning}");
    }
    let registry = gpu.registry();
    let (_, width) = sink_of(&project, &plan).map_err(|d| Failure::Invalid(located(shown, d)))?;
    // ADR 0038 (M4.1): every play side, routed with `--route` on the output
    // device; one sink without a route plays as before.
    let sides = signal_project::device::play_sides(&project, &plan);
    // ADR 0038 §5: a side of another layout than stereo is converted too.
    let routed = sides.len() > 1 || !args.route.is_empty() || sides.iter().any(|s| s.width != 2);
    let (width, sinks, routes, secondaries, mixes) = if routed {
        // Listing is read-only: the output device's channels, so that a
        // route past them is refused for that channel, not for the run, and
        // whether another device a route names is present.
        let list = if null {
            Vec::new()
        } else {
            signal_audio::devices().unwrap_or_default()
        };
        let outputs = || {
            list.iter()
                .filter(|d| d.direction == signal_audio::Direction::Output)
        };
        let clock = outputs().find(|d| match &args.device {
            Some(name) => &d.name == name,
            None => d.default,
        });
        let system = SoundSystem {
            roles: args
                .route
                .iter()
                .map(|r| {
                    let placement = match &r.device {
                        None => Placement::Clock,
                        Some(name) if clock.is_some_and(|c| &c.name == name) => Placement::Clock,
                        // The null driver plays the clock device's channels
                        // only: another device is not heard.
                        Some(name) if null => Placement::Missing(
                            name.clone(),
                            "the null driver plays no other device".to_owned(),
                        ),
                        Some(name) if outputs().any(|d| &d.name == name) => {
                            Placement::Other(name.clone())
                        }
                        Some(name) => {
                            Placement::Missing(name.clone(), "no output of that name".to_owned())
                        }
                    };
                    let binding = RoleBinding {
                        placement,
                        channels: r.channels.clone(),
                        ..RoleBinding::clock(Vec::new())
                    };
                    (r.role.clone(), binding)
                })
                .collect(),
        };
        let channels = clock.map(|d| {
            d.configs
                .iter()
                .map(|c| usize::from(c.channels))
                .max()
                .unwrap_or(0)
        });
        let routing = route(&sides, &system, channels);
        for notice in &routing.notices {
            eprintln!("signal: {notice}");
        }
        let secondaries = routing
            .secondaries()
            .into_iter()
            .map(|r| SecondarySpec {
                selector: DeviceSelector::Name(r.device.clone()),
                name: r.device,
                roles: r.roles,
                sources: r.sources,
                targets: r.targets,
            })
            .collect::<Vec<_>>();
        (
            routing.width(),
            routing.addresses(),
            Some(routing.targets()),
            secondaries,
            routing.mixes(),
        )
    } else {
        (width, Vec::new(), None, Vec::new(), Vec::new())
    };
    // ADR 0038 §7: every capture side, routed on the inputs `--capture`
    // names (the default input otherwise).
    let captures = signal_project::device::capture_sides(&project, &plan);
    let captures = if captures.is_empty() {
        Vec::new()
    } else if null {
        eprintln!(
            "signal: the null driver captures nothing; {} read 0",
            captures
                .iter()
                .map(|c| c.address.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        Vec::new()
    } else {
        let list = signal_audio::devices().unwrap_or_default();
        let default_input = list
            .iter()
            .find(|d| d.direction == signal_audio::Direction::Input && d.default)
            .map(|d| d.name.clone());
        let bindings = args
            .capture
            .iter()
            .map(|c| (c.role.clone(), (c.device.clone(), c.channels.clone())))
            .collect();
        let (routed, notices) =
            signal_output::route_captures(&captures, &bindings, default_input.as_deref());
        for notice in &notices {
            eprintln!("signal: {notice}");
        }
        let mut specs: Vec<CaptureSpec> = Vec::new();
        for side in routed {
            let signal_output::Captured::Device(name) = &side.from else {
                continue;
            };
            let spec_side = CaptureSideSpec {
                address: side.address.clone(),
                role: side.role.clone(),
                width: side.width,
                channels: side
                    .channels
                    .iter()
                    .map(|c| c.map(|c| usize::from(c) - 1))
                    .collect(),
            };
            match specs.iter_mut().find(|s| s.name == *name) {
                Some(spec) => spec.sides.push(spec_side),
                None => specs.push(CaptureSpec {
                    selector: DeviceSelector::Name(name.clone()),
                    name: name.clone(),
                    sides: vec![spec_side],
                }),
            }
        }
        specs
    };
    let seed = project.seed;
    let selector = args
        .device
        .clone()
        .map_or(DeviceSelector::Default, DeviceSelector::Name);
    // ADR 0036 (the owner's decision of 2026-10-23): the device's clock is
    // the run's. CoreAudio plays at the rate the output runs at, never
    // switching it; the project's `sample_rate` is its renders' rate.
    let rate = if null {
        project.sample_rate
    } else {
        match live_rate(&selector, project.sample_rate) {
            Ok((name, rate)) => {
                if let Some(notice) = rate_notice(&name, &project.name, project.sample_rate, rate) {
                    eprintln!("signal: {notice}");
                }
                rate
            }
            Err(_) => project.sample_rate,
        }
    };
    for note in project.sample_notes(rate) {
        eprintln!("signal: note: {note}");
    }
    let limit = args.seconds.map(|s| (s * f64::from(rate)).round() as u64);

    // ADR 0036: sized for the period the device runs at (its own while it
    // runs for another app).
    let period = if null {
        args.buffer
    } else {
        output_period(&selector, BufferRequest::Frames(args.buffer)).unwrap_or(args.buffer)
    };
    let mut config = RealtimeConfig::with_buffer(rate, seed, u64::from(period));
    config.engine.threads = args.threads as usize;
    if args.record_boundary_data {
        // About a second of delivered results per latent instance.
        let latent = plan
            .instances
            .iter()
            .filter(|i| i.descriptor.latency.is_some())
            .count();
        config.engine.record_boundary_data = true;
        config.boundary_data = (rate as usize).saturating_mul(latent.max(1));
    }
    config.rt = RtOptions {
        policy: args.rt_policy,
        computation: args.rt_computation,
        trace: args.rt_trace,
    };
    let (mut runner, controller) = realtime_routed(
        &plan,
        registry,
        config,
        Some(rt_thread::mach_semaphores),
        &sinks,
    )
    .map_err(|e| Failure::Internal(e.to_string()))?;
    // ADR 0038 §5: each side in its role's layout.
    runner.convert(mixes);
    // ADR 0057 §2: the `dmx` slots, sent as Art-Net to their roles' nodes.
    let mut data_sides = signal_project::device::data_sides(&project, &plan);
    data_sides.sort_by(|a, b| a.address.cmp(&b.address));
    let artnet = if data_sides.is_empty() {
        None
    } else {
        let targets: Vec<_> = data_sides
            .iter()
            .map(|side| {
                let target = args
                    .artnet
                    .iter()
                    .find(|(role, _)| *role == side.role)
                    .map(|(_, t)| *t);
                match target {
                    Some(t) => eprintln!(
                        "signal: {} ({}): Art-Net to {} universe {}",
                        side.role, side.address, t.address, t.universe
                    ),
                    None => eprintln!(
                        "signal: {} ({}): not sent (nothing binds it: --artnet {}=IP)",
                        side.role, side.address, side.role
                    ),
                }
                target
            })
            .collect();
        let sender = signal_output::ArtNetSender::new(targets)
            .map_err(|e| Failure::Io(format!("Art-Net socket: {e}")))?;
        Some((runner.send_data(signal_output::data_hop(rate)), sender))
    };
    // ADR 0057 §1: the `osc` slots, each from its role's listener; a
    // capture side like an audio one, recorded with the session.
    let record_frames = signal_ui::player::input_record_frames(rate, args.record_session.is_some());
    let mut osc_listeners = Vec::new();
    let mut osc_records = Vec::new();
    let mut osc_inputs = Vec::new();
    let mut midi_feeds = Vec::new();
    let sides = signal_project::device::control_sides(&project, &plan);
    // The `osc` sides bound, one listener per address: roles bound to the
    // same address share its socket.
    let bound: Vec<(usize, (String, signal_output::osc::OscRoute))> = sides
        .iter()
        .enumerate()
        .filter(|(_, side)| side.kind != signal_project::device::MIDI)
        .filter_map(|(index, side)| {
            let (_, address) = args.osc.iter().find(|(role, _)| *role == side.role)?;
            let route = signal_output::osc::OscRoute {
                role: side.role.clone(),
                names: side.ports.clone(),
            };
            Some((index, (address.clone(), route)))
        })
        .collect();
    let bindings: Vec<_> = bound.iter().map(|(_, b)| b.clone()).collect();
    let (listeners, opened) = signal_output::osc::listen_each(&bindings);
    osc_listeners.extend(listeners);
    let mut opened: std::collections::BTreeMap<usize, signal_output::osc::Opened> =
        bound.iter().map(|(index, _)| *index).zip(opened).collect();
    for (index, side) in sides.into_iter().enumerate() {
        // ADR 0057 §3: a `midi` slot, from the CoreMIDI sources named.
        if side.kind == signal_project::device::MIDI {
            let filter = args
                .midi
                .iter()
                .filter_map(|m| m.split_once('='))
                .find(|(role, _)| *role == side.role)
                .map(|(_, name)| name.to_owned());
            let Some(filter) = filter else {
                eprintln!(
                    "signal: {} ({}): reads 0 (nothing binds it: --midi {}=NAME)",
                    side.role, side.address, side.role
                );
                continue;
            };
            let (feed, source) = signal_audio::midi_in::MidiFeed::start(&filter, &side.ports)
                .map_err(|e| Failure::Io(format!("MIDI for {}: {e}", side.role)))?;
            eprintln!(
                "signal: {} ({}): MIDI from {}",
                side.role,
                side.address,
                if feed.sources.is_empty() {
                    format!("no source named `{filter}` yet")
                } else {
                    feed.sources.join(", ")
                }
            );
            let (input, record) = signal_output::inputs::RunInput::new(
                side.address.clone(),
                side.ports.len(),
                Box::new(source),
                (args.buffer as usize).max(signal_output::MAX_CALLBACK_FRAMES),
                record_frames,
            );
            osc_inputs.push(input);
            osc_records.extend(record);
            midi_feeds.push(feed);
            continue;
        }
        let Some((_, address)) = args.osc.iter().find(|(role, _)| *role == side.role) else {
            eprintln!(
                "signal: {} ({}): reads 0 (nothing binds it: --osc {}=IP:PORT)",
                side.role, side.address, side.role
            );
            continue;
        };
        let (source, local) = match opened.remove(&index) {
            Some(Ok(opened)) => opened,
            Some(Err(e)) => return Err(Failure::Io(format!("OSC on {address}: {e}"))),
            None => continue,
        };
        eprintln!(
            "signal: {} ({}): OSC on {local}, /{}/{{{}}}",
            side.role,
            side.address,
            side.role,
            side.ports.join(",")
        );
        let (input, record) = signal_output::inputs::RunInput::new(
            side.address.clone(),
            side.ports.len(),
            Box::new(source),
            (args.buffer as usize).max(signal_output::MAX_CALLBACK_FRAMES),
            record_frames,
        );
        osc_inputs.push(input);
        osc_records.extend(record);
    }
    runner.set_inputs(osc_inputs);
    if let Some(error) = runner.waiter_error() {
        eprintln!("signal: warning: no semaphores ({error}); the semaphore workers park");
    }
    // The placement is made while the plan is prepared (auditor-1-006).
    for warning in gpu.placement_warnings() {
        eprintln!("signal: {warning}");
    }
    let provenance = provenance::build(&project.files);
    let recorder = SessionRecorder::new(&project, registry, rate, seed, provenance)
        .map_err(|e| Failure::Internal(e.to_string()))?;
    // The review of 99b764b: a run not recorded keeps no version's plan and
    // samples (as Signal.app's), so its memory does not grow with edits.
    let recorder = if args.record_session.is_some() {
        recorder
    } else {
        recorder.without_history()
    };
    let watch = if args.watch {
        let watcher = ProjectWatcher::new(dir).map_err(|e| Failure::Io(e.to_string()))?;
        Some((watcher, Instant::now()))
    } else {
        None
    };
    let mut control = Control {
        controller,
        live: match args.record_boundary_data {
            true => LiveRecorder::new(recorder, registry.clone()).with_boundary_data(),
            false => LiveRecorder::new(recorder, registry.clone()),
        },
        registry,
        gpu: &gpu,
        dir,
        watch,
        current: project,
        rate,
        edits: Edits::default(),
        artnet,
        osc: (osc_listeners, osc_records, midi_feeds),
    };

    let stopper = Stopper::listen(args.seconds.is_some());
    let stop = stopper.stopped();

    let ended = if null {
        play_null(args, &mut control, runner, width, routes, limit, stop)?
    } else {
        play_device(
            args,
            &mut control,
            runner,
            width,
            (routes, secondaries, captures),
            limit,
            stop,
        )?
    };

    let mut live = control.live;
    // The stopped runner's own status: its last one may not have reached
    // the control thread, and the boundary records are checked against it.
    live.status(&ended.status);
    if let Err(error) = live.finish(ended.status.next_frame) {
        eprintln!("signal: the session's end was not recorded: {error}");
    }
    let boundaries = live.recorder().boundaries().cloned();
    if let Some(reason) = boundaries.as_ref().and_then(|b| b.reason.as_ref()) {
        eprintln!(
            "signal: warning: the session's boundary records are incomplete ({reason}); it replays only with --ideal"
        );
    }
    let refused = live.refused().to_vec();
    for message in &refused {
        eprintln!("signal: not recorded: {message}");
    }
    // Each output requested is written, whichever of them fails (the review
    // of 99b764b): a failed session never loses the audio, nor the reverse.
    let mut unwritten: Vec<Failure> = Vec::new();
    if let Some(dir) = &args.record_session {
        let mut recorder = live.into_recorder();
        // The GPU devices the run's latent modules could use (M2.7-8, M2.7-2).
        recorder.set_devices(gpu.devices());
        if let Err(error) = recorder.write(dir) {
            unwritten.push(match error {
                SessionError::Io { .. } => Failure::Io(error.to_string()),
                error => Failure::Internal(error.to_string()),
            });
        }
    }
    if let (Some(path), Some(samples)) = (&args.record_audio, &ended.audio)
        && let Err(failure) = write_wav(path, samples, ended.device_channels, rate)
    {
        unwritten.push(failure);
    }
    if !unwritten.is_empty() {
        let first = unwritten.remove(0);
        for later in &unwritten {
            eprintln!("signal: {}", later.message());
        }
        return Err(first);
    }

    if let Some(fault) = ended.fault {
        return Err(Failure::Device(fault));
    }
    let status = ended.status;
    if let Some(failure) = status.failure {
        return Err(Failure::Internal(failure.to_string()));
    }
    let commands = control.controller.command_overflows();
    let overflows = [
        commands,
        status.log_overflows,
        ended.meter_overflows,
        status.status_overflows,
        status.engine_log_overflows,
        status.input_overflows,
    ];
    let total: u64 = overflows.iter().sum();
    let stats = ended.stats;
    let driver = if null { "null" } else { "coreaudio" };
    let scheduling = &ended.scheduling;
    if json {
        let output = json!({
            "project": dir.display().to_string(),
            "driver": driver,
            "frames": status.next_frame.0,
            "sample_rate": rate,
            "sink_channels": width,
            "device_channels": ended.device_channels,
            "buffer": args.buffer,
            "device": ended.joined.map(|j| json!({
                "shared": j.shared,
                "period": j.period,
                "set_buffer": j.set_buffer,
            })),
            "threads": scheduling.threads,
            "workers": scheduling.workers.len(),
            "scheduling": {
                "path": scheduling.path(),
                "summary": scheduling.summary(),
                "workers": scheduling.workers.iter().map(ToString::to_string).collect::<Vec<_>>(),
                "no_workgroup": scheduling.no_workgroup,
            },
            "callbacks": stats.callbacks,
            "xruns": {
                "total": stats.xruns,
                "stream_errors": stats.stream_errors,
                "overruns": stats.overruns,
            },
            "worst_callback_ratio": stats.worst_callback_ratio,
            "p99_callback_ratio": stats.p99_callback_ratio,
            "median_callback_ratio": stats.median_callback_ratio,
            "rt_policy": args.rt_policy.name(),
            "rt_computation": args.rt_computation.fraction(),
            "waiter": ended.waiter,
            "wake": ended.wake.as_ref().map(wake_json),
            "rt_demotions": {
                "exposed": false,
                "samples": ended.demotions.samples,
                "sampled_timeshare": ended.demotions.sampled_timeshare,
                "unsampled": ended.demotions.unsampled,
            },
            "clipped": ended.clipped,
            "hangs": control.controller.hangs(),
            "late": status.late,
            "late_results": status.late_results,
            "queue_overflows": {
                "total": total,
                "commands": commands,
                "log": status.log_overflows,
                "meters": ended.meter_overflows,
                "status": status.status_overflows,
                "engine_log": status.engine_log_overflows,
                "input": status.input_overflows,
            },
            "edits": {
                "sets": control.edits.sets,
                "swaps": control.edits.swaps,
                "errors": control.edits.errors,
            },
            "refused": refused,
            "session": args.record_session.as_ref().map(|d| d.display().to_string()),
            "boundaries": boundaries.as_ref().map(|b| json!({
                "complete": b.complete,
                "data": b.data,
                "delivered": b.delivered,
                "missed": b.missed,
                "reason": b.reason,
            })),
            "audio": args.record_audio.as_ref().map(|p| p.display().to_string()),
            "secondaries": ended.secondaries,
            "captures": ended.captures,
        });
        print_stdout(&serde_json::to_string_pretty(&output).unwrap_or_default());
    } else {
        let wake = ended.wake.as_ref().map_or(String::new(), |w| {
            let us = |ns: u64| ns as f64 / 1e3;
            format!(
                "\nwake latency {:.1} / {:.1} / {:.1} µs (median / p99 / max; {} of {} wakes seen)\n\
                 last worker joined {:.1} / {:.1} µs after the callback's start; slowest task p99 {:.1} µs",
                us(w.wake.median_ns),
                us(w.wake.p99_ns),
                us(w.wake.max_ns),
                w.wakes_observed,
                w.wakes_signalled,
                us(w.last_join.median_ns),
                us(w.last_join.p99_ns),
                us(w.slowest_task.p99_ns)
            )
        });
        print_stdout(&format!(
            "played {} frames at {rate} Hz ({width} sink channels on {} device channels) with the {driver} driver\n\
             threads {} ({} workers), scheduling {}\n\
             wake policy {} (computation {} of the period, workers block on {}){wake}\n\
             xruns {} ({} stream errors, {} overruns)\n\
             worst callback {:.3} of its period (p99 {:.2}, median {:.2})\n\
             clipped samples {}\n\
             queue overflows {total}\n\
             late commands {}\n\
             late GPU results {}{}",
            status.next_frame.0,
            ended.device_channels,
            scheduling.threads,
            scheduling.workers.len(),
            scheduling.summary(),
            args.rt_policy,
            args.rt_computation.fraction(),
            ended.waiter,
            stats.xruns,
            stats.stream_errors,
            stats.overruns,
            stats.worst_callback_ratio,
            stats.p99_callback_ratio,
            stats.median_callback_ratio,
            ended.clipped,
            status.late,
            status.late_results,
            ended
                .secondaries
                .iter()
                .map(|s| format!("\n{}", secondary_line(s)))
                .chain(
                    ended
                        .captures
                        .iter()
                        .map(|c| format!("\n{}", capture_line(c)))
                )
                .collect::<String>()
        ));
    }
    Ok(())
}

/// The null driver on this thread, in chunks of `--buffer` frames, with the
/// control step between chunks; paced to real time unless `--fast`.
fn play_null(
    args: &PlayArgs,
    control: &mut Control<'_>,
    runner: Runner,
    width: usize,
    routes: Option<Vec<Option<usize>>>,
    limit: Option<u64>,
    stop: &AtomicBool,
) -> Result<Ended, Failure> {
    let rate = control.rate;
    let workers = runner.workers();
    let scheduling = Scheduling::ordinary(workers.threads(), workers.count(), "null driver");
    let mut driver = NullDriver::new(rate, width, control.current.seed);
    driver
        .start(runner)
        .map_err(|e| Failure::Internal(e.to_string()))?;
    // ADR 0038 §9: the null driver captures nothing; a recorded session
    // says its sources read 0.
    control.live.set_inputs(
        std::mem::take(&mut control.osc.1)
            .into_iter()
            .map(|record| (record, None))
            .collect(),
    );
    eprintln!(
        "signal: playing {} at {rate} Hz with the null driver; press Enter to stop",
        args.project.display()
    );
    report_scheduling(&scheduling);
    let stats = CallbackStats::default();
    let mut audio = args.record_audio.is_some().then(Vec::new);
    let began = Cell::new(Instant::now());
    let start = Instant::now();
    let mut played = 0u64;
    let mut stopping: Option<Instant> = None;
    loop {
        let left = limit.map_or(u64::MAX, |limit| limit - played);
        // A failed engine plays only silence: stop (docs/semantics.md §14).
        if left == 0 || control.controller.status().failure.is_some() {
            break;
        }
        // Stopped: once every command sent has applied (or a second has
        // passed), so an edit just made is played and recorded.
        if stop.load(Ordering::Relaxed) {
            let since = *stopping.get_or_insert_with(Instant::now);
            if control.controller.in_flight() == 0 || since.elapsed() > Duration::from_secs(1) {
                break;
            }
        }
        let chunk = left.min(u64::from(args.buffer));
        driver
            .run_with(
                chunk,
                || began.set(Instant::now()),
                |out| {
                    // Timed between the callback's start and its output:
                    // exactly `Runner::process`. Statistics only.
                    stats.record(out.len() / width, began.get().elapsed(), rate);
                    if let Some(audio) = audio.as_mut() {
                        audio.extend_from_slice(out);
                    }
                },
            )
            .map_err(|e| Failure::Internal(e.to_string()))?;
        played += chunk;
        control.step();
        if !args.fast {
            let due = start + Duration::from_secs_f64(played as f64 / f64::from(rate));
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                thread::sleep(wait);
            }
        }
    }
    let runner = driver
        .stop()
        .map_err(|e| Failure::Internal(e.to_string()))?
        .ok_or_else(|| Failure::Internal("the null driver lost the runner".to_owned()))?;
    control.controller.poll(&mut Recording(&mut control.live));
    // The review of 99b764b: with routes, the recording is what a device of
    // as many channels as they need would get (`--route main=3,4` on its
    // channels 3 and 4), not the run's frame before the map.
    let mut device_channels = width;
    if let Some(routes) = routes {
        device_channels = signal_audio::ChannelMap::width_for_routes(1, &routes);
        let map = signal_audio::ChannelMap::with_routes(device_channels, routes)
            .map_err(|e| Failure::Internal(e.to_string()))?;
        if let Some(samples) = audio.as_mut() {
            let mut mapped = vec![0.0; samples.len() / width.max(1) * device_channels];
            map.scatter(samples, &mut mapped);
            *samples = mapped;
        }
    }
    Ok(Ended {
        status: runner.status(),
        clipped: runner.clipped(),
        meter_overflows: runner.meter_overflows(),
        stats: stats.snapshot(),
        device_channels,
        scheduling,
        audio,
        waiter: runner.schedule_stats().waiter,
        wake: runner.wake_stats(),
        demotions: Demotions::default(),
        fault: None,
        joined: None,
        secondaries: Vec::new(),
        captures: Vec::new(),
    })
}

/// Writes interleaved samples as `signal render` writes `audio.wav`: 32-bit
/// float.
pub(crate) fn write_wav(
    path: &Path,
    samples: &[f32],
    channels: usize,
    rate: u32,
) -> Result<(), Failure> {
    let io = |e: hound::Error| Failure::Io(format!("{}: {e}", path.display()));
    let spec = hound::WavSpec {
        channels: u16::try_from(channels).map_err(|e| Failure::Internal(e.to_string()))?,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut wav = hound::WavWriter::create(path, spec).map_err(io)?;
    for &sample in samples {
        wav.write_sample(sample).map_err(io)?;
    }
    wav.finalize().map_err(io)
}
