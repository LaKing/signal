//! The cpal glue (ADR 0011): device listing, the output stream and the input
//! stream (metering only), and the real-time workers' lifecycle around the
//! output stream (ADR 0019 §4). The only code that calls cpal; everything it
//! decides is in [`choose_output`], [`plan_join`] (ADR 0036: what of a device
//! may be changed), [`OutputCallback`], [`InputCallback`](crate::input::InputCallback), [`CallbackStats`]
//! and [`Scheduling`].

use cpal::traits::DeviceTrait;
use cpal::traits::StreamTrait;
use cpal::{BufferSize, Device, Stream, StreamConfig};
use signal_engine::{Computation, Workers};
use signal_output::fade::fade_frames;
use signal_output::inputs::InputRecord;
use signal_output::{Driver, DriverError, Runner};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::callback::{CallbackControl, FeedControl, OutputCallback};
use crate::capture::SourceSlot;
use crate::config::{
    AudioError, Choice, Direction, choose_output, fault_message, rate_moved, start_failure,
};
use crate::join::{BufferRequest, JoinPlan, plan_join};
use crate::map::ChannelMap;
use crate::rt_thread;
use crate::scheduling::{Scheduling, TimeConstraint, WorkerPath};
use crate::stats::{CallbackStats, StreamFault};

mod capture;
mod listing;
mod secondary;
mod sides;

use capture::Capture;
pub use capture::{CaptureSideSpec, CaptureSpec, CaptureStatus, InputCapture};
pub use listing::{
    DeviceSelector, DevicesSeen, device_state, devices, devices_seen, live_rate, output_period,
    output_rate, physical_format,
};
use listing::{current_rate, find, info, state_of, workgroup_of};
#[cfg(test)]
use secondary::aggregate_overlap;
use secondary::{SECONDARY_RETRY, Secondary};
pub use secondary::{SecondarySpec, SecondaryStatus};

/// How long [`CoreAudioDriver::stop`] waits for the callback to hand the
/// Runner back.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the driver waits for the workers to enter or leave real-time
/// scheduling. A worker that takes longer still runs the request later.
const WORKER_TIMEOUT: Duration = Duration::from_secs(1);

/// How often the device list is read again when it changed while matching.
const MATCH_ATTEMPTS: usize = 3;

/// How long [`CoreAudioDriver::stop`] waits at least for a stream the audio
/// system stopped ([`StreamFault`]), which calls no more back (or two of
/// its longest periods, if longer: a callback under way hands the Runner
/// back).
const FAULT_STOP_TIMEOUT: Duration = Duration::from_millis(50);

fn host_error(error: impl std::fmt::Display) -> AudioError {
    AudioError::Host(error.to_string())
}

fn name_of(device: &Device) -> Result<String, AudioError> {
    Ok(device.description().map_err(host_error)?.name().to_owned())
}

/// Takes the workers out of real-time scheduling ([`rt_thread::exit`]),
/// waiting up to [`WORKER_TIMEOUT`]; a late worker still does it later, or
/// when its thread ends.
fn release_workers(workers: &Workers) {
    let generation = workers.post(|_| rt_thread::exit());
    let _ = workers.wait(generation, WORKER_TIMEOUT);
}

/// Why a start was refused: the device changed between the open, which
/// decided `open` (and sized the engine for its period), and the start,
/// which reads `now` (ADR 0036).
fn join_moved(device: &str, open: JoinPlan, now: JoinPlan) -> String {
    let what = if now.shared && !open.shared {
        "another app started playing on it, and Signal sets no buffer on a device in use".to_owned()
    } else {
        format!(
            "its buffer is now {} frames, not the {} the run was prepared for",
            now.period, open.period
        )
    };
    format!("the device '{device}' changed since the run was prepared: {what}; play again")
}

/// Nanoseconds since `epoch`, read when a callback runs: the time base the
/// clock adapter's marks and pulls share (ADR 0052 §2). Not the callback's
/// CoreAudio time stamp: an output stream's is when its buffer will be
/// played, ahead of now by that device's buffer and safety offset, so two
/// devices' stamps are offset by the difference, a bias in the linearised
/// fill and a false stop where it exceeds the stop detection's reach (the
/// owner's "scraps of sound", 2026-11-06: the clock at 128 frames, the Mac
/// Studio Speakers at their own larger buffer). `Instant::now` reads the
/// commpage clock: no allocation, lock or system call.
fn callback_time(epoch: Instant) -> Option<u64> {
    u64::try_from(epoch.elapsed().as_nanos()).ok()
}

/// What a started stream holds.
struct Running {
    stream: Stream,
    control: CallbackControl,
    workers: Workers,
    /// The clock callback's feed slots, one per secondary device.
    feeds: FeedControl,
}

/// How a driver maps the Runner's audio frame to the device's channels.
enum Mapping {
    /// One sink of this many channels, on device channels 1 to its width.
    Identity(usize),
    /// One sink of this many channels, on these device channels (from 0).
    Targets(usize, Vec<usize>),
    /// Several play sides (ADR 0038): each channel's device channel, if any.
    Routes(Vec<Option<usize>>),
}

/// A [`Driver`] on a CoreAudio output device, through cpal.
/// [`start`](Driver::start) puts the Runner's worker threads into real-time
/// scheduling, then builds and plays the output stream, whose callback is an
/// [`OutputCallback`]; [`stop`](Driver::stop) asks it for the Runner back,
/// takes the workers out of real-time scheduling, then stops and drops the
/// stream on the calling thread.
pub struct CoreAudioDriver {
    device: Device,
    name: String,
    choice: Choice,
    /// The buffer the Setup asks for (ADR 0036).
    request: BufferRequest,
    /// How the open decided to join the device (ADR 0036); each start
    /// keeps to it or refuses.
    plan: JoinPlan,
    map: ChannelMap,
    stats: Arc<CallbackStats>,
    running: Option<Running>,
    scheduling: Option<Scheduling>,
    /// The secondary devices (ADR 0052), in their slots' order.
    secondaries: Vec<Secondary>,
    /// The time base of every callback's time ([`callback_time`]).
    epoch: Instant,
    /// The input devices (ADR 0038 §8).
    captures: Vec<CaptureSpec>,
    /// Frames of record ring per capture side, when the run records its
    /// inputs (ADR 0038 §9).
    record_frames: Option<usize>,
    /// The last start's input devices.
    captured: Vec<Capture>,
    /// The last start's records, until taken.
    records: Vec<InputRecord>,
}

impl CoreAudioDriver {
    /// Opens the output device named `name` (the default output device
    /// without one) for a sink of `sink_channels` at `sample_rate`, with
    /// `buffer` frames requested when Signal is the device's only client (a
    /// device in use keeps its own buffer, ADR 0036). `sample_rate` must be
    /// the rate the device runs at ([`live_rate`]): Signal does not resample,
    /// and [`start`](Driver::start) switches no device's rate; it refuses a
    /// device found at another.
    pub fn open(
        name: Option<&str>,
        sample_rate: u32,
        buffer: u32,
        sink_channels: usize,
    ) -> Result<CoreAudioDriver, AudioError> {
        let selector = name.map_or(DeviceSelector::Default, |n| {
            DeviceSelector::Name(n.to_owned())
        });
        CoreAudioDriver::open_selected(&selector, sample_rate, buffer, sink_channels, None)
    }

    /// [`open`](CoreAudioDriver::open) for the device `selector` names, with
    /// sink channel *i* on device channel `targets[i]` (from 0) when given
    /// ([`ChannelMap::with_targets`]), else the identity map. The device's
    /// configuration is chosen wide enough for the targets
    /// ([`ChannelMap::width_for`]).
    pub fn open_selected(
        selector: &DeviceSelector,
        sample_rate: u32,
        buffer: u32,
        sink_channels: usize,
        targets: Option<Vec<usize>>,
    ) -> Result<CoreAudioDriver, AudioError> {
        CoreAudioDriver::open_with(
            selector,
            sample_rate,
            BufferRequest::Frames(buffer),
            sink_channels,
            targets,
        )
    }

    /// [`open_selected`](CoreAudioDriver::open_selected) with the buffer
    /// `request` (ADR 0036): the frames are requested only when Signal is
    /// the device's only client; a device that runs for another app, or
    /// [`BufferRequest::Device`], keeps its own buffer. Which applies is
    /// decided here, once ([`period`](CoreAudioDriver::period),
    /// [`joined`](CoreAudioDriver::joined)); [`start`](Driver::start) keeps
    /// to it, or refuses when the device changed so that it no longer holds.
    pub fn open_with(
        selector: &DeviceSelector,
        sample_rate: u32,
        request: BufferRequest,
        sink_channels: usize,
        targets: Option<Vec<usize>>,
    ) -> Result<CoreAudioDriver, AudioError> {
        let mapping = match targets {
            Some(targets) => Mapping::Targets(sink_channels, targets),
            None => Mapping::Identity(sink_channels),
        };
        CoreAudioDriver::open_mapped(selector, sample_rate, request, mapping)
    }

    /// [`open_with`](CoreAudioDriver::open_with) for a run of several play
    /// sides (ADR 0038): channel *i* of the run's audio frame on device
    /// channel `routes[i]` (from 0), or not played
    /// ([`ChannelMap::with_routes`]); the device's configuration is chosen
    /// wide enough for the highest route.
    pub fn open_routed(
        selector: &DeviceSelector,
        sample_rate: u32,
        request: BufferRequest,
        routes: Vec<Option<usize>>,
    ) -> Result<CoreAudioDriver, AudioError> {
        CoreAudioDriver::open_mapped(selector, sample_rate, request, Mapping::Routes(routes))
    }

    fn open_mapped(
        selector: &DeviceSelector,
        sample_rate: u32,
        request: BufferRequest,
        mapping: Mapping,
    ) -> Result<CoreAudioDriver, AudioError> {
        let device = find(Direction::Output, selector)?;
        let info = info(&device, Direction::Output, None)?;
        let width = match &mapping {
            Mapping::Identity(sink) => *sink,
            Mapping::Targets(sink, targets) => ChannelMap::width_for(*sink, targets),
            Mapping::Routes(routes) => ChannelMap::width_for_routes(1, routes),
        };
        let plan = plan_join(request, &state_of(&device));
        // A buffer that is not set is not checked against the range: it is
        // the device's own (as for the input).
        let choice = match choose_output(&info, sample_rate, plan.period, width) {
            Err(AudioError::BufferSize { min, max, .. }) if plan.set_buffer.is_none() => {
                let mut choice =
                    choose_output(&info, sample_rate, plan.period.clamp(min, max), width)?;
                choice.buffer = plan.period;
                choice
            }
            other => other?,
        };
        let channels = usize::from(choice.channels);
        let map = match mapping {
            Mapping::Targets(sink, targets) => ChannelMap::with_targets(sink, channels, targets)?,
            Mapping::Identity(sink) => ChannelMap::new(sink, channels),
            // A route past the configuration chosen (the routing knew the
            // device's widest one) is not heard, as the routing refuses
            // channels the device lacks.
            Mapping::Routes(routes) => ChannelMap::with_routes(
                channels,
                routes
                    .into_iter()
                    .map(|r| r.filter(|&t| t < channels))
                    .collect(),
            )?,
        };
        Ok(CoreAudioDriver {
            device,
            name: info.name,
            map,
            choice,
            request,
            plan,
            stats: Arc::new(CallbackStats::default()),
            running: None,
            scheduling: None,
            secondaries: Vec::new(),
            epoch: Instant::now(),
            captures: Vec::new(),
            record_frames: None,
            captured: Vec::new(),
            records: Vec::new(),
        })
    }

    /// The frames a callback is expected to hold, decided at the open
    /// (ADR 0036): what the engine is sized for.
    pub fn period(&self) -> u32 {
        self.plan.period
    }

    /// How the open decided to join the device, which every start keeps
    /// to: whether it was in use, and what is set.
    pub fn joined(&self) -> Option<JoinPlan> {
        Some(self.plan)
    }

    /// The device's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The channel map.
    pub fn map(&self) -> &ChannelMap {
        &self.map
    }

    /// The callback statistics.
    pub fn stats(&self) -> Arc<CallbackStats> {
        Arc::clone(&self.stats)
    }

    /// Why the audio system stopped the playing stream, in plain words, with
    /// the device's rate read now; `None` while it plays (or before a start).
    /// Control thread: it reads the device.
    pub fn fault(&self) -> Option<String> {
        let fault = self.stats.fault()?;
        let now = current_rate(&self.device, Direction::Output);
        Some(fault_message(
            &self.name,
            fault,
            self.choice.sample_rate,
            now,
        ))
    }

    /// How the last start scheduled the worker threads (`None` before one).
    pub fn scheduling(&self) -> Option<&Scheduling> {
        self.scheduling.as_ref()
    }

    /// Puts each worker into the time-constraint policy of the device's
    /// period and then into the device's I/O workgroup, or the policy alone
    /// where there is no workgroup ([`rt_thread::enter`]), and says which
    /// path each took. A worker that does not answer within
    /// [`WORKER_TIMEOUT`] is reported pending (it enters later).
    fn schedule(&self, workers: &Workers, computation: Computation) -> Scheduling {
        let count = workers.count();
        if count == 0 {
            return Scheduling::ordinary(workers.threads(), 0, "no worker threads");
        }
        let workgroup = workgroup_of(&self.device);
        let no_workgroup = workgroup.as_ref().err().cloned();
        let policy = TimeConstraint::for_period(
            self.choice.buffer,
            self.choice.sample_rate,
            rt_thread::timebase(),
            computation,
        );
        type Slots = Vec<Option<(WorkerPath, u32)>>;
        let paths: Arc<Mutex<Slots>> = Arc::new(Mutex::new(vec![None; count]));
        let slots = Arc::clone(&paths);
        // The request owns its workgroup reference until every worker has
        // run it; each joined worker retains its own.
        let generation = workers.post(move |w| {
            let path = rt_thread::enter(&policy, workgroup.as_ref().map_err(String::as_str));
            let port = rt_thread::current_port();
            let mut slots = slots.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(slot) = slots.get_mut(w) {
                *slot = Some((path, port));
            }
        });
        let _ = workers.wait(generation, WORKER_TIMEOUT);
        let paths = paths.lock().unwrap_or_else(PoisonError::into_inner);
        Scheduling {
            threads: workers.threads(),
            workers: paths
                .iter()
                .map(|p| {
                    p.as_ref().map_or_else(
                        || WorkerPath::None("pending: no answer within 1 s".to_owned()),
                        |(path, _)| path.clone(),
                    )
                })
                .collect(),
            no_workgroup,
            ports: paths
                .iter()
                .flatten()
                .filter(|(path, _)| !matches!(path, WorkerPath::None(_)))
                .map(|&(_, port)| port)
                .collect(),
        }
    }
}

impl Driver for CoreAudioDriver {
    fn sample_rate(&self) -> u32 {
        self.choice.sample_rate
    }

    fn channels(&self) -> usize {
        usize::from(self.choice.channels)
    }

    fn max_frames(&self) -> usize {
        self.choice.max_frames as usize
    }

    fn start(&mut self, runner: Runner) -> Result<(), DriverError> {
        if self.running.is_some() {
            return Err(DriverError::Running);
        }
        // ADR 0036: a device that runs for another app is joined as it is,
        // and no device's rate is switched: the run must be at its rate.
        let state = state_of(&self.device);
        let now = state
            .rate
            .or_else(|| current_rate(&self.device, Direction::Output));
        if let Some(now) = now
            && now != self.choice.sample_rate
        {
            return Err(DriverError::Device(rate_moved(
                &self.name,
                self.choice.sample_rate,
                now,
            )));
        }
        // The open's decision holds, or the start is refused: never a
        // silent change of the period the engine was sized for.
        let plan = self.plan;
        let now_plan = plan_join(self.request, &state);
        let left = plan.shared && !now_plan.shared;
        if now_plan != plan && !(left && state.buffer.is_none_or(|b| b == plan.period)) {
            return Err(DriverError::Device(join_moved(&self.name, plan, now_plan)));
        }
        // Before the first block: the workers enter real-time scheduling.
        let mut runner = runner;
        // The input devices (ADR 0038 §8), opened before the output so the
        // run's first block finds its sources fed; one that fails reads 0.
        let mut run_inputs = Vec::new();
        self.captured.clear();
        self.records.clear();
        for spec in self.captures.clone() {
            let opened = self.open_capture(&spec);
            run_inputs.extend(opened.inputs);
            self.records.extend(opened.records);
            self.captured.push(opened.capture);
        }
        // Beside a run's control inputs (ADR 0057 §1), set before.
        runner.add_inputs(run_inputs);
        let fade = fade_frames(self.choice.sample_rate);
        runner.fade_in(fade);
        let workers = runner.workers();
        self.scheduling = Some(self.schedule(&workers, runner.rt_options().computation));
        let (callback, control) = OutputCallback::new(
            runner,
            self.map.clone(),
            self.max_frames(),
            self.choice.sample_rate,
            Arc::clone(&self.stats),
        );
        let (mut callback, feeds) = callback
            .with_fade_out(fade)
            .with_feeds(self.secondaries.len());
        let config = StreamConfig {
            channels: self.choice.channels,
            sample_rate: self.choice.sample_rate,
            buffer_size: plan
                .set_buffer
                .map_or(BufferSize::Default, BufferSize::Fixed),
        };
        // A new stream: an earlier one's fault is forgotten.
        self.stats.clear_fault();
        let stats = Arc::clone(&self.stats);
        let wanted = self.choice.sample_rate;
        let before = current_rate(&self.device, Direction::Output);
        // Never shown bare (CoreAudio's "Unknown property"): with the rates.
        let failed = |error: cpal::Error| {
            let after = current_rate(&self.device, Direction::Output);
            DriverError::Device(start_failure(
                &self.name,
                wanted,
                before,
                after,
                "CoreAudio",
                &error.to_string(),
            ))
        };
        // The error callback runs on cpal's listener threads, the overload's
        // (an xrun) on the audio thread: atomics only. cpal 0.18.2 reports a
        // rate change (`StreamInvalidated`) only for a device opened by its
        // id: the system default output's stream (`DefaultOutputMonitor`)
        // has no rate listener, its AudioUnit converts the rate and plays on;
        // its loss without another default is `DeviceNotAvailable`.
        let epoch = self.epoch;
        let built = {
            self.device.build_output_stream(
                config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    callback.fill_at(data, callback_time(epoch));
                },
                move |error: cpal::Error| {
                    stats.stream_error();
                    match error.kind() {
                        cpal::ErrorKind::StreamInvalidated => {
                            stats.stream_fault(StreamFault::RateChanged);
                        }
                        cpal::ErrorKind::DeviceNotAvailable => {
                            stats.stream_fault(StreamFault::Gone);
                        }
                        _ => {}
                    }
                },
                None,
            )
        };
        let stream = match built {
            Ok(stream) => stream,
            Err(error) => {
                release_workers(&workers);
                return Err(failed(error));
            }
        };
        // cpal 0.18.2 sets the nominal rate while it builds a stream when the
        // device's differs (its `set_sample_rate`): a rate that changed since
        // the check above would have been switched. Read again; refuse.
        let after = state_of(&self.device).rate;
        if let Some(after) = after
            && after != wanted
        {
            drop(stream);
            release_workers(&workers);
            return Err(DriverError::Device(rate_moved(&self.name, wanted, after)));
        }
        if let Err(error) = stream.play() {
            drop(stream);
            release_workers(&workers);
            return Err(failed(error));
        }
        self.running = Some(Running {
            stream,
            control,
            workers,
            feeds,
        });
        // The secondary devices, once the clock device plays: one that
        // cannot be opened is reported in its status, not refused.
        for secondary in &mut self.secondaries {
            secondary.reason = None;
            secondary.retry_at = None;
            secondary.backoff = SECONDARY_RETRY;
            secondary.opened = 0;
        }
        let _ = self.poll_secondaries();
        Ok(())
    }

    fn stop(&mut self) -> Result<Option<Runner>, DriverError> {
        let Some(Running {
            stream,
            mut control,
            workers,
            feeds,
        }) = self.running.take()
        else {
            return Ok(None);
        };
        control.request_stop();
        // A stream the audio system stopped calls no more back: its Runner
        // is dropped with it, here.
        let timeout = if self.stats.fault().is_some() {
            let periods =
                2.0 * f64::from(self.choice.max_frames) / f64::from(self.choice.sample_rate.max(1));
            FAULT_STOP_TIMEOUT.max(Duration::from_secs_f64(periods))
        } else {
            STOP_TIMEOUT
        };
        let deadline = Instant::now() + timeout;
        let runner = loop {
            if let Some(runner) = control.take_runner() {
                break Some(runner);
            }
            if Instant::now() >= deadline {
                break None;
            }
            thread::sleep(Duration::from_millis(1));
        };
        let _ = stream.pause();
        // No block runs any more: the workers leave real-time scheduling.
        release_workers(&workers);
        // The callback, and the Runner if it was never handed back, are
        // dropped here, on this thread.
        drop(stream);
        drop(feeds);
        for capture in &mut self.captured {
            if let Some(stream) = capture.stream.take() {
                let _ = stream.pause();
            }
            capture.slots.iter_mut().for_each(SourceSlot::collect);
        }
        // The secondary devices play out what their adapters hold (the
        // fade-out), then stop.
        let rate = self.choice.sample_rate;
        if let Some(drain) = self.secondaries.iter().map(|s| s.drain(rate)).max()
            && !drain.is_zero()
        {
            thread::sleep(drain);
        }
        for secondary in &mut self.secondaries {
            secondary.stop();
        }
        match runner {
            Some(runner) => Ok(Some(runner)),
            None => Err(DriverError::Device(
                "the device stopped calling back before handing the runner back".to_owned(),
            )),
        }
    }
}

impl Drop for CoreAudioDriver {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::aggregate_overlap;

    /// ADR 0052 §9: a device inside the aggregate in use, an aggregate
    /// holding the clock device, or two aggregates sharing a device, are
    /// said; unrelated devices are not.
    #[test]
    fn an_aggregate_overlap_is_reported() {
        let inside = aggregate_overlap("SSL", (10, &[3, 4]), (3, &[]));
        assert!(inside.is_some_and(|n| n.contains("inside the clock device")));
        let holding = aggregate_overlap("Agg", (3, &[]), (10, &[3, 4]));
        assert!(holding.is_some_and(|n| n.contains("holding the clock device")));
        let sharing = aggregate_overlap("Agg2", (10, &[3, 4]), (11, &[4, 5]));
        assert!(sharing.is_some_and(|n| n.contains("sharing a device")));
        assert_eq!(aggregate_overlap("Speakers", (3, &[]), (5, &[])), None);
    }
}
