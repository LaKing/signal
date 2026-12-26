//! Outputs that follow the main one on their own clocks.

use std::sync::Arc;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{BufferSize, Stream, StreamConfig};
use serde::Serialize;
use signal_output::adapter::{AdapterConfig, clock_adapter};

use super::callback_time;
use super::listing::{
    DeviceSelector, current_rate, find, id_of, info, object_by_id, object_of, state_of,
};
use crate::callback::FeedControl;
use crate::config::{AudioError, Direction, choose_output, rate_moved};
use crate::device_props;
use crate::join::FALLBACK_PERIOD;
use crate::secondary::{SecondaryCallback, SecondaryFeed, SecondaryState, SecondaryStats};

/// How long a secondary device whose stream failed waits before it is
/// opened again (ADR 0052 §6: on return its routes are rebuilt); each
/// failed open doubles it, up to [`SECONDARY_RETRY_MAX`], so a device that
/// keeps failing costs the control thread an open now and then only.
pub(super) const SECONDARY_RETRY: Duration = Duration::from_secs(1);

/// The longest wait between two opens of a failing secondary device.
pub(super) const SECONDARY_RETRY_MAX: Duration = Duration::from_secs(30);

/// The most [`CoreAudioDriver::stop`] lets the secondary devices play out
/// what their adapters hold (the clock's fade-out included) before their
/// streams stop: each waits its adapter's latency, its periods and its
/// stop's fade.
const SECONDARY_DRAIN_MAX: Duration = Duration::from_millis(250);

/// A secondary output device of a routed run (ADR 0052 §1): a device other
/// than the clock device that roles play on through a clock adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecondarySpec {
    /// The device.
    pub selector: DeviceSelector,
    /// Its name, as the Setup names it.
    pub name: String,
    /// The roles it plays.
    pub roles: Vec<String>,
    /// The channels of the run's audio frame it carries.
    pub sources: Vec<usize>,
    /// Per source, its device channel (from 0).
    pub targets: Vec<usize>,
}

/// A secondary device's status (ADR 0052 §6), for `signal play`'s status
/// line and `devices`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SecondaryStatus {
    /// The device's name.
    pub name: String,
    /// The roles it plays.
    pub roles: Vec<String>,
    /// Always `adapted`: its clock is not the engine's.
    pub clock: &'static str,
    /// `starting`, `locking`, `locked`, `suspect` or `absent`.
    pub state: SecondaryState,
    /// Its nominal rate while its stream runs.
    pub rate: Option<u32>,
    /// The clock device's rate, when the two differ (the converter's
    /// nominal ratio is `clock_rate / rate`).
    pub clock_rate: Option<u32>,
    /// How far its clock runs from the clock device's, ppm.
    pub drift_ppm: f64,
    /// From a frame's time on the clock device to its playing on this one,
    /// ms: the adapter's latency plus the device's own.
    pub latency_ms: Option<f64>,
    /// Repeats and skips (ADR 0052 §3).
    pub slips: u64,
    /// Splices to F* after its clock jumped or ran beyond the loop (ADR
    /// 0052 §6), in its current stream.
    pub resyncs: u64,
    /// Times its routes were rebuilt after the device came back.
    pub rebuilds: u64,
    /// Samples held within the device's range or the output ceiling after
    /// the conversion, in its current stream (the Runner's own clipped and
    /// held counts are before it).
    pub held: u64,
    /// Why it is not playing, when it is not.
    pub reason: Option<String>,
}

/// One secondary device of a driver, and its stream while it plays.
pub(super) struct Secondary {
    pub(super) spec: SecondarySpec,
    pub(super) stats: Arc<SecondaryStats>,
    pub(super) stream: Option<Stream>,
    /// The open stream's rate and the device's own latency in frames.
    pub(super) open: Option<(u32, Option<u32>)>,
    pub(super) reason: Option<String>,
    pub(super) retry_at: Option<Instant>,
    /// The wait before the next open after this one fails.
    pub(super) backoff: Duration,
    /// The system's device list when it last failed: a change opens it
    /// again before its wait is over.
    pub(super) listed: Option<Vec<u32>>,
    /// The open stream's period, frames.
    pub(super) period: u32,
    /// Streams opened (the first included).
    pub(super) opened: u64,
}

/// ADR 0052 §9: why a device `name` routed on its own also plays through
/// the clock device, if it does: `clock` and `own` are the two devices'
/// objects with their active sub-devices (empty: no aggregate). An
/// aggregate's own drift correction is left alone; the overlap is said.
pub(super) fn aggregate_overlap(
    name: &str,
    clock: (u32, &[u32]),
    own: (u32, &[u32]),
) -> Option<String> {
    if clock.1.contains(&own.0) {
        Some(format!(
            "{name}: it is also inside the clock device, an aggregate; it plays there and here, through two clocks (reported, not refused)"
        ))
    } else if own.1.contains(&clock.0) {
        Some(format!(
            "{name}: it is an aggregate holding the clock device; the clock device plays there and here (reported, not refused)"
        ))
    } else if own.1.iter().any(|d| clock.1.contains(d)) {
        Some(format!(
            "{name}: it is an aggregate sharing a device with the clock device's aggregate (reported, not refused)"
        ))
    } else {
        None
    }
}

impl Secondary {
    pub(super) fn new(spec: SecondarySpec) -> Secondary {
        Secondary {
            spec,
            stats: Arc::new(SecondaryStats::default()),
            stream: None,
            open: None,
            reason: None,
            retry_at: None,
            backoff: SECONDARY_RETRY,
            listed: None,
            period: 0,
            opened: 0,
        }
    }

    /// Opens and plays the device's stream at the rate it runs at, with its
    /// own buffer (Signal changes neither), its adapter's input going into
    /// the clock callback's `slot`. `clock` is the clock device's rate,
    /// period and largest callback. Control thread.
    /// Returns a notice for channels the device lacks.
    pub(super) fn start(
        &mut self,
        clock: (u32, u32, u32),
        clock_id: Option<&str>,
        epoch: Instant,
        feeds: &mut FeedControl,
        slot: usize,
    ) -> Result<Option<String>, String> {
        let (clock_rate, clock_period, clock_max) = clock;
        let name = self.spec.name.clone();
        let device = find(Direction::Output, &self.spec.selector).map_err(|e| e.to_string())?;
        // A second stream on the clock device would sum roles on its
        // channels (never summed, ADR 0038 §4): the routing put it on the
        // clock, or the system default moved onto it since.
        if clock_id.is_some() && id_of(&device).as_deref() == clock_id {
            return Err(format!("{name}: it is the clock device now"));
        }
        let info = info(&device, Direction::Output, None).map_err(|e| e.to_string())?;
        let state = state_of(&device);
        let rate = state
            .rate
            .or_else(|| current_rate(&device, Direction::Output))
            .ok_or_else(|| format!("{name}: its rate cannot be read"))?;
        let period = state.buffer.unwrap_or(FALLBACK_PERIOD);
        let width = self.spec.targets.iter().map(|t| t + 1).max().unwrap_or(1);
        // The device's buffer is its own: never set, so not checked
        // against the range (as the clock device's when it is in use).
        let choice = match choose_output(&info, rate, period, width) {
            Err(AudioError::BufferSize { min, max, .. }) => {
                let mut choice = choose_output(&info, rate, period.clamp(min, max), width)
                    .map_err(|e| e.to_string())?;
                choice.buffer = period;
                choice
            }
            other => other.map_err(|e| e.to_string())?,
        };
        let channels = usize::from(choice.channels);
        let missing: Vec<String> = self
            .spec
            .targets
            .iter()
            .filter(|t| **t >= channels)
            .map(|t| (t + 1).to_string())
            .collect();
        let (sources, targets): (Vec<usize>, Vec<usize>) = self
            .spec
            .sources
            .iter()
            .zip(&self.spec.targets)
            .filter(|(_, t)| **t < channels)
            .map(|(s, t)| (*s, *t))
            .unzip();
        if sources.is_empty() {
            return Err(format!(
                "{name}: none of its channels exists (the device has {channels})"
            ));
        }
        let config = AdapterConfig::new(
            sources.len(),
            clock_rate,
            rate,
            clock_period as usize,
            period as usize,
        );
        let (input, output) = clock_adapter(config).map_err(|e| format!("{name}: {e}"))?;
        let stats = Arc::new(SecondaryStats::default());
        let max_frames = (choice.max_frames as usize).max(period as usize);
        let mut callback = SecondaryCallback::new(output, targets, max_frames, Arc::clone(&stats));
        let errors = Arc::clone(&stats);
        let stream_config = StreamConfig {
            channels: choice.channels,
            sample_rate: rate,
            buffer_size: BufferSize::Default,
        };
        let stream = device
            .build_output_stream(
                stream_config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    callback.fill(data, channels, callback_time(epoch));
                },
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
        // cpal switches the rate while it builds when it differs: a rate
        // that moved since the read would have been switched. Refuse.
        if let Some(after) = state_of(&device).rate
            && after != rate
        {
            drop(stream);
            return Err(rate_moved(&name, rate, after));
        }
        if !feeds.set(
            slot,
            Some(SecondaryFeed::new(
                input,
                sources,
                clock_max as usize,
                Arc::clone(&stats),
            )),
        ) {
            return Err(format!("{name}: the clock callback took no feed"));
        }
        if let Err(error) = stream.play() {
            feeds.set(slot, None);
            return Err(format!("{name}: {error}"));
        }
        let latency = object_of(&device)
            .ok()
            .and_then(device_props::output_latency);
        self.stats = stats;
        self.stream = Some(stream);
        self.open = Some((rate, latency));
        self.reason = None;
        self.retry_at = None;
        self.backoff = SECONDARY_RETRY;
        self.listed = None;
        self.period = period;
        self.opened += 1;
        let mut notes: Vec<String> = Vec::new();
        if !missing.is_empty() {
            notes.push(format!(
                "{name}: device channel{} {} do{} not exist (the device has {channels}); not heard there",
                if missing.len() == 1 { "" } else { "s" },
                missing.join(", "),
                if missing.len() == 1 { "es" } else { "" }
            ));
        }
        // ADR 0052 §9: a device inside the aggregate in use (or an
        // aggregate holding the clock device) is reported, not refused.
        if let (Some(clock), Ok(own)) = (clock_id, object_of(&device))
            && let Ok(clock) = object_by_id(clock)
        {
            let clock_subs = device_props::active_sub_devices(clock);
            let own_subs = device_props::active_sub_devices(own);
            notes.extend(aggregate_overlap(
                &name,
                (clock, &clock_subs),
                (own, &own_subs),
            ));
        }
        Ok((!notes.is_empty()).then(|| notes.join("; ")))
    }

    /// How long its stream should play on after the clock stopped: its
    /// adapter's latency, its periods (the stop detection) and the fade.
    pub(super) fn drain(&self, clock_rate: u32) -> Duration {
        let Some((rate, _)) = self.open else {
            return Duration::ZERO;
        };
        let latency = self.stats.snapshot().latency_frames / f64::from(clock_rate.max(1));
        let periods = 3.0 * f64::from(self.period) / f64::from(rate.max(1));
        Duration::from_secs_f64((latency + periods + 0.010).max(0.0)).min(SECONDARY_DRAIN_MAX)
    }

    /// Stops and drops its stream (control thread).
    pub(super) fn stop(&mut self) {
        if let Some(stream) = self.stream.take() {
            let _ = stream.pause();
            drop(stream);
        }
        self.open = None;
    }

    pub(super) fn status(&self, clock_rate: u32) -> SecondaryStatus {
        let now = self.stats.snapshot();
        let playing = self.stream.is_some() && !self.stats.is_gone();
        let rate = self.open.map(|(rate, _)| rate);
        // Before its first callback the adapter has published nothing.
        let latency_ms = self
            .open
            .filter(|_| playing && now.callbacks > 0)
            .map(|(rate, own)| {
                let adapter = now.latency_frames / f64::from(clock_rate.max(1));
                let device = f64::from(own.unwrap_or(0)) / f64::from(rate.max(1));
                (adapter + device) * 1000.0
            });
        SecondaryStatus {
            name: self.spec.name.clone(),
            roles: self.spec.roles.clone(),
            clock: "adapted",
            state: if playing {
                now.state
            } else if self.reason.is_some() || self.stats.is_gone() {
                SecondaryState::Absent
            } else {
                SecondaryState::Starting
            },
            rate,
            clock_rate: rate.filter(|r| *r != clock_rate).map(|_| clock_rate),
            drift_ppm: if playing { now.drift_ppm } else { 0.0 },
            latency_ms,
            slips: now.slips,
            resyncs: now.resyncs,
            rebuilds: self.opened.saturating_sub(1),
            held: now.held,
            reason: self.reason.clone(),
        }
    }
}
