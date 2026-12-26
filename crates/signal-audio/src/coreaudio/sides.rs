//! The driver's captures and secondary outputs, watched while it plays.

use std::sync::Arc;
use std::time::Instant;

use signal_output::inputs::{InputRecord, InputSource, RunInput};

use super::CoreAudioDriver;
use super::capture::{
    Capture, CaptureSideSpec, CaptureSpec, CaptureStatus, ClockSide, OpenedCapture,
    connect_capture, input_stream, probe_capture,
};
use super::listing::id_of;
use super::secondary::{
    SECONDARY_RETRY, SECONDARY_RETRY_MAX, Secondary, SecondarySpec, SecondaryStatus,
};
use crate::capture::{CaptureFeed, SideFeed, SideSink, SourceSlot, capture_ring, swap_source};
use crate::rt_thread;
use crate::secondary::SecondaryStats;

impl CoreAudioDriver {
    /// With the secondary devices `specs` (ADR 0052): each start opens
    /// their streams beside the clock device's, each stop stops them, and
    /// [`poll_secondaries`](CoreAudioDriver::poll_secondaries) rebuilds one
    /// that failed once it is back. A secondary device that cannot be opened
    /// never fails the run: its status says why it is not heard.
    pub fn with_secondaries(mut self, specs: Vec<SecondarySpec>) -> CoreAudioDriver {
        self.secondaries = specs.into_iter().map(Secondary::new).collect();
        self
    }

    /// With the input devices `specs` (ADR 0038 §7–8): each start opens
    /// their streams and feeds the run's sources from them, through a ring
    /// for the clock device's input, a clock adapter for another device's
    /// (ADR 0052 §8). With `record_frames`, each capture side's words are
    /// recorded into a ring of that many frames
    /// ([`take_input_records`](CoreAudioDriver::take_input_records)). An
    /// input that cannot be opened never fails the run: its sources read 0
    /// and its status says why.
    pub fn with_captures(
        mut self,
        specs: Vec<CaptureSpec>,
        record_frames: Option<usize>,
    ) -> CoreAudioDriver {
        self.captures = specs;
        self.record_frames = record_frames;
        self
    }

    /// [`with_captures`](CoreAudioDriver::with_captures) on a driver held
    /// by reference (control thread, before a start).
    pub fn set_captures(&mut self, specs: Vec<CaptureSpec>, record_frames: Option<usize>) {
        self.captures = specs;
        self.record_frames = record_frames;
    }

    /// The input devices' status.
    pub fn captures(&self) -> Vec<CaptureStatus> {
        self.captured.iter().map(Capture::status).collect()
    }

    /// The last start's input records (ADR 0038 §9), once.
    pub fn take_input_records(&mut self) -> Vec<InputRecord> {
        std::mem::take(&mut self.records)
    }

    /// The clock device's side of an input's open.
    fn clock_side(&self) -> ClockSide {
        ClockSide {
            id: id_of(&self.device),
            rate: self.choice.sample_rate,
            period: self.plan.period as usize,
            max_frames: self.choice.max_frames as usize,
            epoch: self.epoch,
        }
    }

    /// Opens input device `spec` for the run (control thread): one
    /// [`RunInput`] per capture side, and its stream at the rate it runs at
    /// with its own buffer. The clock device's own input goes through
    /// rings; another device's through adapters, handed to the run's
    /// sources so that it can go away and come back (hot-plug): one absent
    /// now still gets its sources, read as 0 until it opens.
    pub(super) fn open_capture(&self, spec: &CaptureSpec) -> OpenedCapture {
        let clock = self.clock_side();
        let probe = probe_capture(spec, &clock);
        let mut capture = Capture {
            spec: spec.clone(),
            rate: None,
            adapted: true,
            stats: Arc::new(SecondaryStats::default()),
            counts: Vec::new(),
            dropped: Arc::default(),
            reason: None,
            stream: None,
            slots: Vec::new(),
            retry_at: None,
            backoff: SECONDARY_RETRY,
            listed: None,
            unclear: false,
        };
        let mut inputs = Vec::new();
        let mut records = Vec::new();
        let mut add =
            |capture: &mut Capture, side: &CaptureSideSpec, source: Box<dyn InputSource>| {
                let (mut input, record) = RunInput::new(
                    side.address.clone(),
                    side.width,
                    source,
                    clock.max_frames,
                    self.record_frames,
                );
                // A device may go and come back (ADR 0038 §10): its gaps fade.
                input.fade_gaps();
                capture.counts.push(input.counts());
                inputs.push(input);
                records.extend(record);
            };
        match probe {
            Ok(probe) if !probe.adapted => {
                capture.adapted = false;
                let channels = usize::from(probe.channels);
                let mut feeds = Vec::new();
                for side in &spec.sides {
                    let channels_of = side
                        .channels
                        .iter()
                        .map(|c| c.filter(|&c| c < channels))
                        .collect();
                    let (tx, rx) = capture_ring(side.width, probe.period as usize, clock.period);
                    feeds.push(SideFeed::new(
                        channels_of,
                        SideSink::Ring(tx),
                        probe.max_frames,
                        Arc::clone(&capture.dropped),
                    ));
                    add(&mut capture, side, Box::new(rx));
                }
                let feed = CaptureFeed::new(feeds, self.epoch, probe.rate);
                match input_stream(&spec.name, &probe, feed, &capture.stats) {
                    Ok(stream) => {
                        capture.stream = Some(stream);
                        capture.rate = Some(probe.rate);
                    }
                    Err(reason) => capture.reason = Some(reason),
                }
            }
            probe => {
                for side in &spec.sides {
                    let (slot, source) = swap_source();
                    capture.slots.push(slot);
                    add(&mut capture, side, Box::new(source));
                }
                let opened = probe.and_then(|probe| connect_capture(&mut capture, &probe, &clock));
                if let Err(reason) = opened {
                    capture.reason = Some(reason);
                    capture.listed = rt_thread::device_ids().ok();
                    capture.retry_at = Some(Instant::now() + SECONDARY_RETRY);
                }
            }
        }
        OpenedCapture {
            inputs,
            records,
            capture,
        }
    }

    /// Control thread, now and then while running (with
    /// [`poll_secondaries`](CoreAudioDriver::poll_secondaries)): an input
    /// device whose stream reported it gone is stopped, its sources read 0;
    /// one not capturing is opened again, at most every
    /// [`SECONDARY_RETRY`] (doubling to [`SECONDARY_RETRY_MAX`]) or at once
    /// when the system's device list changed, with fresh adapters. The
    /// clock device's own input goes with the run. Returns what changed.
    pub fn poll_captures(&mut self) -> Vec<String> {
        let mut notices = Vec::new();
        if self.running.is_none() {
            return notices;
        }
        let clock = self.clock_side();
        let now = Instant::now();
        for capture in &mut self.captured {
            if capture.slots.is_empty() {
                continue;
            }
            capture.slots.iter_mut().for_each(SourceSlot::collect);
            // A clear the full queue refused at the last poll, again.
            if capture.unclear && capture.stream.is_none() {
                capture.unclear = !capture.slots.iter_mut().all(|slot| slot.set(None));
            }
            if capture.stream.is_some() && capture.stats.is_gone() {
                capture.stream = None;
                capture.unclear = !capture.slots.iter_mut().all(|slot| slot.set(None));
                capture.reason = Some("the device went away or its stream failed".to_owned());
                capture.listed = rt_thread::device_ids().ok();
                capture.retry_at = Some(now + SECONDARY_RETRY);
                capture.backoff = SECONDARY_RETRY;
                notices.push(format!(
                    "{}: gone; {} reads silence until it is back",
                    capture.spec.name,
                    capture
                        .spec
                        .sides
                        .iter()
                        .map(|s| s.role.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
                continue;
            }
            let listed_anew = || {
                let now = rt_thread::device_ids().ok();
                capture.listed.is_some() && now != capture.listed
            };
            if capture.stream.is_none()
                && (capture.retry_at.is_none_or(|at| now >= at) || listed_anew())
            {
                let before = capture.reason.clone();
                match probe_capture(&capture.spec, &clock)
                    .and_then(|probe| connect_capture(capture, &probe, &clock))
                {
                    Ok(()) => notices.push(format!(
                        "{}: capturing {} through a clock adapter",
                        capture.spec.name,
                        capture
                            .spec
                            .sides
                            .iter()
                            .map(|s| s.role.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                    Err(reason) => {
                        if before.as_deref() != Some(reason.as_str()) {
                            notices.push(format!("{reason}; reads silence"));
                        }
                        capture.reason = Some(reason);
                        capture.listed = rt_thread::device_ids().ok();
                        capture.retry_at = Some(now + capture.backoff);
                        capture.backoff = (capture.backoff * 2).min(SECONDARY_RETRY_MAX);
                    }
                }
            }
        }
        notices
    }

    /// The secondary devices' status, in the routing's order.
    pub fn secondaries(&self) -> Vec<SecondaryStatus> {
        self.secondaries
            .iter()
            .map(|s| s.status(self.choice.sample_rate))
            .collect()
    }

    /// Control thread, now and then while running (ADR 0052 §6): a
    /// secondary device whose stream reported it gone (unplugged, its rate
    /// changed) is stopped, its feed emptied; one not playing is opened
    /// again, at most every [`SECONDARY_RETRY`], with a fresh adapter at the
    /// rate it runs at now. Returns what changed, one line each.
    pub fn poll_secondaries(&mut self) -> Vec<String> {
        let mut notices = Vec::new();
        let clock = (
            self.choice.sample_rate,
            self.plan.period,
            self.choice.max_frames,
        );
        let clock_id = id_of(&self.device);
        let Some(running) = self.running.as_mut() else {
            return notices;
        };
        running.feeds.collect();
        let now = Instant::now();
        for (slot, secondary) in self.secondaries.iter_mut().enumerate() {
            if secondary.stream.is_some() && secondary.stats.is_gone() {
                secondary.stop();
                running.feeds.set(slot, None);
                secondary.reason = Some("the device went away or its stream failed".to_owned());
                secondary.listed = rt_thread::device_ids().ok();
                secondary.retry_at = Some(now + SECONDARY_RETRY);
                notices.push(format!(
                    "{}: gone; {} not heard until it is back",
                    secondary.spec.name,
                    secondary.spec.roles.join(", ")
                ));
                continue;
            }
            // A device that failed is opened again when its wait is over,
            // or at once when the system's device list changed (plugged
            // in): one property read per poll in between, never a whole
            // open (tens of milliseconds) of a device that is not there.
            let listed_anew = || {
                let now = rt_thread::device_ids().ok();
                secondary.listed.is_some() && now != secondary.listed
            };
            if secondary.stream.is_none()
                && (secondary.retry_at.is_none_or(|at| now >= at) || listed_anew())
            {
                let before = secondary.reason.clone();
                match secondary.start(
                    clock,
                    clock_id.as_deref(),
                    self.epoch,
                    &mut running.feeds,
                    slot,
                ) {
                    Ok(missing) => {
                        notices.push(format!(
                            "{}: playing {} through a clock adapter",
                            secondary.spec.name,
                            secondary.spec.roles.join(", ")
                        ));
                        notices.extend(missing);
                    }
                    Err(reason) => {
                        if before.as_deref() != Some(reason.as_str()) {
                            notices.push(format!("{reason}; not heard"));
                        }
                        secondary.reason = Some(reason);
                        secondary.listed = rt_thread::device_ids().ok();
                        secondary.retry_at = Some(now + secondary.backoff);
                        secondary.backoff = (secondary.backoff * 2).min(SECONDARY_RETRY_MAX);
                    }
                }
            }
        }
        notices
    }
}
