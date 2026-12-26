//! Inputs opened beside the output, or on their own ([`InputCapture`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{BufferSize, Device, Stream, StreamConfig};
use serde::Serialize;
use signal_core::InstanceAddress;
use signal_output::adapter::{AdapterConfig, clock_adapter};
use signal_output::inputs::{InputCounts, InputRecord, RunInput};

use super::host_error;
use super::listing::{DeviceSelector, current_rate, find, id_of, info, state_of};
use super::secondary::SECONDARY_RETRY;
use crate::capture::{AdaptedSource, CaptureFeed, SideFeed, SideSink, SourceSlot};
use crate::config::{AudioError, Choice, Direction, choose_input, rate_moved};
use crate::input::{InputCallback, InputMeters};
use crate::join::{BufferRequest, FALLBACK_PERIOD, plan_join};
use crate::secondary::{SecondaryState, SecondaryStats};
use crate::stats::CallbackStats;

/// One capture side of a run (ADR 0038 §7): its source and the device's
/// input channels it reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureSideSpec {
    /// The source instance.
    pub address: InstanceAddress,
    /// Its role.
    pub role: String,
    /// Its channels.
    pub width: usize,
    /// Per port, the device's input channel (from 0); `None`: 0.
    pub channels: Vec<Option<usize>>,
}

/// An input device a run captures from, and its capture sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureSpec {
    /// The device.
    pub selector: DeviceSelector,
    /// Its name, as the Setup names it.
    pub name: String,
    /// Its capture sides.
    pub sides: Vec<CaptureSideSpec>,
}

/// An input device's status (ADR 0038 §10, ADR 0052 §6).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CaptureStatus {
    /// The device's name.
    pub name: String,
    /// The roles captured from it.
    pub roles: Vec<String>,
    /// `engine` (the clock device's input, a ring) or `adapted`.
    pub clock: &'static str,
    /// `locking`, `locked`, `suspect` or `absent` (adapted); `engine` reads
    /// `locked` while it runs.
    pub state: SecondaryState,
    /// Its nominal rate.
    pub rate: Option<u32>,
    /// How far its clock runs from the clock device's, ppm (adapted).
    pub drift_ppm: f64,
    /// Frames its sources read as 0 (the ring ran short, or it is gone).
    pub missing: u64,
    /// Frames its input callback could not hand on (a full ring or
    /// adapter): lost before the engine.
    pub dropped: u64,
    /// The largest |sample| its sources read since the start (a level).
    pub peak: f32,
    /// Why it is not captured, when it is not.
    pub reason: Option<String>,
}

/// An input device of a running driver.
pub(super) struct Capture {
    pub(super) spec: CaptureSpec,
    pub(super) rate: Option<u32>,
    pub(super) adapted: bool,
    pub(super) stats: Arc<SecondaryStats>,
    pub(super) counts: Vec<Arc<InputCounts>>,
    /// Frames the input callback could not hand on (a full ring).
    pub(super) dropped: Arc<std::sync::atomic::AtomicU64>,
    pub(super) reason: Option<String>,
    /// Its stream while it captures; stopped after the output.
    pub(super) stream: Option<Stream>,
    /// Per capture side, the run's source to hand a new adapter to when the
    /// device opens again (hot-plug); empty for the clock device's own
    /// input, which goes with the run.
    pub(super) slots: Vec<SourceSlot>,
    pub(super) retry_at: Option<Instant>,
    /// The wait before the next open after this one fails.
    pub(super) backoff: Duration,
    /// The system's device list when it last failed: a change opens it
    /// again before its wait is over.
    pub(super) listed: Option<Vec<u32>>,
    /// Its sources' clear, refused by a full queue, still to be sent.
    pub(super) unclear: bool,
}

/// What an opened input device gives the run.
pub(super) struct OpenedCapture {
    pub(super) inputs: Vec<RunInput>,
    pub(super) records: Vec<InputRecord>,
    pub(super) capture: Capture,
}

/// The clock device's side of an input's open: what its adapters convert
/// to and time against.
#[derive(Clone)]
pub(super) struct ClockSide {
    pub(super) id: Option<String>,
    pub(super) rate: u32,
    pub(super) period: usize,
    pub(super) max_frames: usize,
    pub(super) epoch: Instant,
}

/// An input device found and its format chosen, not yet opened.
pub(super) struct Probe {
    pub(super) device: Device,
    pub(super) rate: u32,
    pub(super) period: u32,
    pub(super) channels: u16,
    pub(super) max_frames: usize,
    /// Another crystal (or rate) than the clock device's: through adapters.
    pub(super) adapted: bool,
}

/// Finds input device `spec` and chooses its format: the rate it runs at,
/// its own buffer (Signal changes neither). Control thread.
pub(super) fn probe_capture(spec: &CaptureSpec, clock: &ClockSide) -> Result<Probe, String> {
    let name = &spec.name;
    let device = find(Direction::Input, &spec.selector).map_err(|e| e.to_string())?;
    let info = info(&device, Direction::Input, None).map_err(|e| e.to_string())?;
    let state = state_of(&device);
    let rate = state
        .rate
        .or_else(|| current_rate(&device, Direction::Input))
        .ok_or_else(|| format!("{name}: its rate cannot be read"))?;
    let period = state.buffer.unwrap_or(FALLBACK_PERIOD);
    let choice = match choose_input(&info, rate, period) {
        Err(AudioError::BufferSize { min, max, .. }) => {
            let mut choice =
                choose_input(&info, rate, period.clamp(min, max)).map_err(|e| e.to_string())?;
            choice.buffer = period;
            choice
        }
        other => other.map_err(|e| e.to_string())?,
    };
    // One crystal: the clock device's own input needs no converter.
    let id = id_of(&device);
    let adapted = id.is_none() || id != clock.id || rate != clock.rate;
    Ok(Probe {
        max_frames: (choice.max_frames as usize).max(period as usize),
        channels: choice.channels,
        device,
        rate,
        period,
        adapted,
    })
}

/// Opens and plays `probe`'s stream feeding `feed`; its errors mark
/// `stats` gone. Control thread.
pub(super) fn input_stream(
    name: &str,
    probe: &Probe,
    mut feed: CaptureFeed,
    stats: &Arc<SecondaryStats>,
) -> Result<Stream, String> {
    let channels = usize::from(probe.channels);
    let errors = Arc::clone(stats);
    let config = StreamConfig {
        channels: probe.channels,
        sample_rate: probe.rate,
        buffer_size: BufferSize::Default,
    };
    let stream = probe
        .device
        .build_input_stream(
            config,
            move |data: &[f32], _: &cpal::InputCallbackInfo| feed.capture(data, channels),
            move |error: cpal::Error| {
                errors.stream_error();
                if matches!(
                    error.kind(),
                    cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::DeviceNotAvailable
                ) {
                    errors.device_gone();
                }
            },
            None,
        )
        .map_err(|e| format!("{name}: {e}"))?;
    if let Some(after) = state_of(&probe.device).rate
        && after != probe.rate
    {
        drop(stream);
        return Err(rate_moved(name, probe.rate, after));
    }
    stream.play().map_err(|e| format!("{name}: {e}"))?;
    Ok(stream)
}

/// Opens an adapted capture's device again (or the first time) and hands
/// each side's run source a fresh adapter at the rate it runs at now.
/// Control thread.
pub(super) fn connect_capture(
    capture: &mut Capture,
    probe: &Probe,
    clock: &ClockSide,
) -> Result<(), String> {
    let name = capture.spec.name.clone();
    let channels = usize::from(probe.channels);
    let stats = Arc::new(SecondaryStats::default());
    let mut feeds = Vec::new();
    let mut sources = Vec::new();
    for side in &capture.spec.sides {
        let config = AdapterConfig::new(
            side.width.max(1),
            probe.rate,
            clock.rate,
            probe.period as usize,
            clock.period,
        );
        let (input, output) = clock_adapter(config).map_err(|e| format!("{name}: {e}"))?;
        let channels_of = side
            .channels
            .iter()
            .map(|c| c.filter(|&c| c < channels))
            .collect();
        feeds.push(SideFeed::new(
            channels_of,
            SideSink::Adapter(input),
            probe.max_frames,
            Arc::clone(&capture.dropped),
        ));
        sources.push(AdaptedSource::new(output, clock.epoch, Arc::clone(&stats)));
    }
    let feed = CaptureFeed::new(feeds, clock.epoch, probe.rate);
    let stream = input_stream(&name, probe, feed, &stats)?;
    for (slot, source) in capture.slots.iter_mut().zip(sources) {
        if !slot.set(Some(source)) {
            return Err(format!("{name}: its run source is busy; trying again"));
        }
    }
    capture.stats = stats;
    capture.stream = Some(stream);
    capture.rate = Some(probe.rate);
    capture.adapted = true;
    capture.reason = None;
    capture.retry_at = None;
    capture.backoff = SECONDARY_RETRY;
    Ok(())
}

impl Capture {
    pub(super) fn status(&self) -> CaptureStatus {
        let now = self.stats.snapshot();
        let gone = self.stats.is_gone();
        let state = if self.reason.is_some() || gone {
            SecondaryState::Absent
        } else if self.adapted {
            now.state
        } else {
            SecondaryState::Locked
        };
        CaptureStatus {
            name: self.spec.name.clone(),
            roles: self.spec.sides.iter().map(|s| s.role.clone()).collect(),
            clock: if self.adapted { "adapted" } else { "engine" },
            state,
            rate: self.rate,
            drift_ppm: if self.adapted { now.drift_ppm } else { 0.0 },
            missing: self
                .counts
                .iter()
                .map(|c| c.missing.load(std::sync::atomic::Ordering::Relaxed))
                .sum(),
            peak: self.counts.iter().map(|c| c.peak()).fold(0.0, f32::max),
            dropped: self.dropped.load(std::sync::atomic::Ordering::Relaxed),
            reason: self
                .reason
                .clone()
                .or_else(|| gone.then(|| "the device went away or its stream failed".to_owned())),
        }
    }
}

/// A playing input stream, for metering only: its callback is an
/// [`InputCallback`], whose meters [`meters`](InputCapture::meters) hands
/// out. Input never reaches a Runner. Dropping it stops and drops the stream
/// on the dropping thread.
pub struct InputCapture {
    pub(super) name: String,
    pub(super) stream: Stream,
    meters: InputMeters,
    pub(super) stats: Arc<CallbackStats>,
}

impl InputCapture {
    /// Opens and starts the input device `selector` names at the rate it
    /// runs at (never switched, ADR 0036; `sample_rate` only when its rate
    /// cannot be read), with every channel it offers there, requesting a buffer of
    /// `buffer` frames (the device's own when it cannot use that), with room
    /// for `capacity` meters between drains.
    pub fn open(
        selector: &DeviceSelector,
        sample_rate: u32,
        buffer: u32,
        capacity: usize,
    ) -> Result<InputCapture, AudioError> {
        InputCapture::open_with(
            selector,
            sample_rate,
            BufferRequest::Frames(buffer),
            capacity,
        )
    }

    /// [`open`](InputCapture::open) with the buffer `request` (ADR 0036): a
    /// device that runs for another app keeps its buffer.
    pub fn open_with(
        selector: &DeviceSelector,
        sample_rate: u32,
        request: BufferRequest,
        capacity: usize,
    ) -> Result<InputCapture, AudioError> {
        let device = find(Direction::Input, selector)?;
        let info = info(&device, Direction::Input, None)?;
        let state = state_of(&device);
        // Never switched (ADR 0036): metered at the rate it runs at.
        let sample_rate = state.rate.or(info.rate).unwrap_or(sample_rate);
        let plan = plan_join(request, &state);
        let fixed = |choice: Choice| match plan.set_buffer {
            Some(_) => BufferSize::Fixed(choice.buffer),
            None => BufferSize::Default,
        };
        let (choice, buffer_size) = match choose_input(&info, sample_rate, plan.period) {
            Ok(choice) => (choice, fixed(choice)),
            Err(AudioError::BufferSize { min, .. }) => {
                (choose_input(&info, sample_rate, min)?, BufferSize::Default)
            }
            Err(error) => return Err(error),
        };
        let config = StreamConfig {
            channels: choice.channels,
            sample_rate,
            buffer_size,
        };
        let (mut callback, meters) = InputCallback::new(usize::from(choice.channels), capacity);
        let stats = Arc::new(CallbackStats::default());
        let errors = Arc::clone(&stats);
        let stream = device
            .build_input_stream(
                config,
                move |data: &[f32], _: &cpal::InputCallbackInfo| callback.capture(data),
                move |_: cpal::Error| errors.stream_error(),
                None,
            )
            .map_err(host_error)?;
        stream.play().map_err(host_error)?;
        Ok(InputCapture {
            name: info.name,
            stream,
            meters,
            stats,
        })
    }

    /// The device's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The meters its callback sent.
    pub fn meters(&mut self) -> &mut InputMeters {
        &mut self.meters
    }

    /// Errors the input stream reported.
    pub fn stream_errors(&self) -> u64 {
        self.stats.snapshot().stream_errors
    }
}

impl Drop for InputCapture {
    fn drop(&mut self) {
        let _ = self.stream.pause();
    }
}
