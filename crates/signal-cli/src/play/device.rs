//! A project played on a device, its side outputs watched.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use signal_audio::{
    BufferRequest, CaptureSpec, CaptureStatus, CoreAudioDriver, Demotions, DeviceSelector,
    Scheduling, SecondarySpec, SecondaryState, SecondaryStatus,
};
use signal_output::{Driver, Runner};

use super::Ended;
use super::args::PlayArgs;
use super::control::{Control, Recording};
use crate::Failure;

/// How often a CoreAudio run polls its secondary devices (ADR 0052 §6).
const SECONDARY_POLL: Duration = Duration::from_millis(500);

/// A secondary device's status line (ADR 0052 §6): `Speakers (cue):
/// adapted, locked, +37.2 ppm, 7.3 ms, 0 slips`, the rates when they differ,
/// why when it is not playing.
pub(super) fn secondary_line(s: &SecondaryStatus) -> String {
    let mut line = format!(
        "{} ({}): {}, {}",
        s.name,
        s.roles.join(", "),
        s.clock,
        s.state.name()
    );
    if let (Some(rate), Some(clock)) = (s.rate, s.clock_rate) {
        line.push_str(&format!(
            ", {} → {} kHz",
            f64::from(clock) / 1e3,
            f64::from(rate) / 1e3
        ));
    }
    if s.state != SecondaryState::Absent {
        line.push_str(&format!(", {:+.1} ppm", s.drift_ppm));
        if let Some(ms) = s.latency_ms {
            line.push_str(&format!(", {ms:.1} ms"));
        }
        line.push_str(&format!(
            ", {} slip{}",
            s.slips,
            if s.slips == 1 { "" } else { "s" }
        ));
    }
    if s.resyncs > 0 {
        line.push_str(&format!(
            ", {} resync{}",
            s.resyncs,
            if s.resyncs == 1 { "" } else { "s" }
        ));
    }
    if s.rebuilds > 0 {
        line.push_str(&format!(", rebuilt {}×", s.rebuilds));
    }
    if s.held > 0 {
        line.push_str(&format!(", {} held", s.held));
    }
    if let Some(reason) = &s.reason {
        line.push_str(&format!(" ({reason})"));
    }
    line
}

/// An input device's status line (ADR 0038 §10): `AT2020USB+ (voice):
/// capture, adapted, locked, +12.0 ppm, peak 0.31, 0 missing`.
pub(super) fn capture_line(c: &CaptureStatus) -> String {
    let mut line = format!(
        "{} ({}): capture, {}, {}",
        c.name,
        c.roles.join(", "),
        c.clock,
        c.state.name()
    );
    if c.state != SecondaryState::Absent {
        if c.clock == "adapted" {
            line.push_str(&format!(", {:+.1} ppm", c.drift_ppm));
        }
        line.push_str(&format!(
            ", peak {:.3}, {} missing, {} dropped",
            c.peak, c.missing, c.dropped
        ));
    }
    if let Some(reason) = &c.reason {
        line.push_str(&format!(" ({reason})"));
    }
    line
}

/// CoreAudio: the device calls the Runner on its own thread; this thread
/// polls at least once per buffer period (so `Stamp::Default`, two buffers
/// ahead, is not yet run) and applies file changes.
pub(super) fn play_device(
    args: &PlayArgs,
    control: &mut Control<'_>,
    runner: Runner,
    width: usize,
    (routes, secondaries, captures): (
        Option<Vec<Option<usize>>>,
        Vec<SecondarySpec>,
        Vec<CaptureSpec>,
    ),
    limit: Option<u64>,
    stop: &AtomicBool,
) -> Result<Ended, Failure> {
    let rate = control.rate;
    let device = |e: &dyn std::fmt::Display| Failure::Device(e.to_string());
    let mut driver = match routes {
        None => CoreAudioDriver::open(args.device.as_deref(), rate, args.buffer, width),
        Some(routes) => {
            let selector = args
                .device
                .clone()
                .map_or(DeviceSelector::Default, DeviceSelector::Name);
            CoreAudioDriver::open_routed(
                &selector,
                rate,
                BufferRequest::Frames(args.buffer),
                routes,
            )
        }
    }
    .map_err(|e| device(&e))?
    .with_secondaries(secondaries)
    .with_captures(
        captures.clone(),
        signal_ui::player::input_record_frames(rate, args.record_session.is_some()),
    );
    let map = driver.map();
    if !map.dropped().is_empty() {
        eprintln!(
            "signal: warning: the device has {} channels; sink channels {}..={} are not played",
            map.device_channels(),
            map.dropped().start + 1,
            map.dropped().end
        );
    }
    driver.start(runner).map_err(|e| device(&e))?;
    // ADR 0038 §9: a recorded session records what the sources read.
    let mut records = signal_ui::player::input_records(driver.take_input_records(), &captures);
    records.extend(
        std::mem::take(&mut control.osc.1)
            .into_iter()
            .map(|r| (r, None)),
    );
    control.live.set_inputs(records);
    let shared = driver.joined().is_some_and(|j| j.shared);
    eprintln!(
        "signal: playing {} at {rate} Hz on '{}' (buffer {} frames{}); press Enter to stop",
        args.project.display(),
        driver.name(),
        driver.period(),
        if shared {
            ", the device's own: it runs for another app"
        } else {
            ""
        }
    );
    let scheduling = driver
        .scheduling()
        .cloned()
        .ok_or_else(|| Failure::Internal("the driver reported no scheduling".to_owned()))?;
    report_scheduling(&scheduling);
    for secondary in driver.secondaries() {
        eprintln!("signal: {}", secondary_line(&secondary));
    }
    for capture in driver.captures() {
        eprintln!("signal: {}", capture_line(&capture));
    }
    let interval = Duration::from_secs_f64(f64::from(driver.period()) / f64::from(rate))
        .min(Duration::from_millis(1));
    let mut polled = Instant::now();
    let mut stopping: Option<Instant> = None;
    let mut demotions = Demotions::default();
    let mut fault = None;
    loop {
        thread::sleep(interval);
        control.step();
        // C6: macOS counts no demotions for a process; sample the policy.
        demotions.sample(&scheduling.ports);
        // ADR 0052 §6: a secondary device gone is stopped, one back is
        // rebuilt; an input device too (hot-plug).
        if polled.elapsed() >= SECONDARY_POLL {
            polled = Instant::now();
            let mut notices = driver.poll_secondaries();
            notices.extend(driver.poll_captures());
            for notice in notices {
                eprintln!("signal: {notice}");
            }
        }
        let status = control.controller.status();
        // A failed engine plays only silence: stop (docs/semantics.md §14).
        if limit.is_some_and(|limit| status.next_frame.0 >= limit) || status.failure.is_some() {
            break;
        }
        // The audio system stopped the stream (its rate changed, it went
        // away): it calls no more back.
        if let Some(stopped) = driver.fault() {
            fault = Some(stopped);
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
    }
    let stats = driver.stats();
    // As they played, before the stop takes their streams down.
    let secondaries_at_stop = driver.secondaries();
    let captures_at_stop = driver.captures();
    // The adapter's counts as of the last callback, should the device not
    // hand the runner back.
    let adapter_counts = (
        control.controller.clipped(),
        control.controller.meter_overflows(),
    );
    let (status, waiter, wake, counts) = match driver.stop() {
        Ok(Some(runner)) => (
            runner.status(),
            runner.schedule_stats().waiter,
            runner.wake_stats(),
            (runner.clipped(), runner.meter_overflows()),
        ),
        Ok(None) => (control.controller.status(), "unknown", None, adapter_counts),
        Err(error) => {
            // A stream the audio system stopped hands no Runner back: the
            // fault says why.
            if fault.is_none() {
                eprintln!("signal: warning: {error}");
            }
            (control.controller.status(), "unknown", None, adapter_counts)
        }
    };
    control.controller.poll(&mut Recording(&mut control.live));
    Ok(Ended {
        secondaries: secondaries_at_stop,
        captures: captures_at_stop,
        status,
        clipped: counts.0,
        meter_overflows: counts.1,
        stats: stats.snapshot(),
        device_channels: driver.channels(),
        scheduling,
        audio: None,
        waiter,
        wake,
        demotions,
        fault,
        joined: driver.joined(),
    })
}

/// `signal: 8 threads (7 workers): workgroup` on stderr.
pub(super) fn report_scheduling(scheduling: &Scheduling) {
    eprintln!(
        "signal: {} threads ({} workers): {}",
        scheduling.threads,
        scheduling.workers.len(),
        scheduling.summary()
    );
}
