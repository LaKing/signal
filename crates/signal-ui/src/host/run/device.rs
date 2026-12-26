//! The output device watched, lost and found again.

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use serde_json::json;
use signal_audio::{DeviceInfo, Direction};

use super::{DEVICE_LOOK, SECONDARY_POLL};
use crate::host::Host;
use crate::player::{Backend, output_state};

/// Whether an output as [`output_state`] gives it can play: it is there, at
/// any rate (ADR 0036: a run plays at the rate the output runs at).
pub(in crate::host) fn ready_at(state: Option<&(String, Option<u32>)>) -> bool {
    state.is_some()
}

/// How often the output is looked at again while a run stopped by the
/// device waits for it (app mode, `plays`): the device list is read again.
const DEVICE_POLL: Duration = Duration::from_secs(1);

/// Retries of a device in a row before the wait ends (a flapping device).
const MAX_DEVICE_RETRIES: u32 = 5;

/// A retried run that played this long resets the count of retries.
const DEVICE_STABLE: Duration = Duration::from_secs(30);

/// What a run stopped by the device waits for.
pub(in crate::host) struct DeviceWait {
    /// The output as last seen ([`output_state`]): its key and rate.
    seen: Option<(String, Option<u32>)>,
    /// When it was last looked at.
    probed: Instant,
    /// Try once at the next look whatever the output: it was there when the
    /// run stopped (a rate switched, a device busy for a moment), or the
    /// project's files changed.
    pub(in crate::host) once: bool,
}

/// What changed between the device lists `before` and `after`, one line per
/// device name: one gone, one plugged in, and another default output.
pub(in crate::host) fn device_changes(before: &[DeviceInfo], after: &[DeviceInfo]) -> Vec<String> {
    let key = |d: &DeviceInfo| d.id.clone().unwrap_or_else(|| d.name.clone());
    let keys = |list: &[DeviceInfo]| list.iter().map(key).collect::<BTreeSet<_>>();
    let (had, has) = (keys(before), keys(after));
    let mut lines = Vec::new();
    let mut said = BTreeSet::new();
    for (list, keys, what) in [(before, &has, "gone"), (after, &had, "plugged in")] {
        for device in list {
            if !keys.contains(&key(device)) && said.insert((device.name.clone(), what)) {
                lines.push(format!("{}: {what}", device.name));
            }
        }
    }
    let default = |list: &[DeviceInfo]| {
        list.iter()
            .find(|d| d.direction == Direction::Output && d.default)
            .map(|d| (key(d), d.name.clone()))
    };
    if let (Some(old), Some((new, name))) = (default(before), default(after))
        && old.0 != new
    {
        lines.push(format!("the system's default output is now {name}"));
    }
    lines
}

impl Host {
    /// The run's output stopped by the audio system (the device's rate
    /// changed, it went away). App mode: the run stops, with the reason in
    /// plain words, and with `plays` it waits for the device
    /// ([`Self::retry_device`]). `signal ui`, `signal mcp`: the run is kept
    /// (what it recorded is written when it finishes) and the fault is
    /// reported once ([`Self::output_fault`]).
    pub(in crate::host) fn check_output(&mut self) {
        let Some(run) = self.run.as_mut() else {
            return;
        };
        if run.fault.is_some() {
            return;
        }
        let Some(fault) = run.output.fault() else {
            // ADR 0052 §6: a secondary device gone is stopped, one back is
            // rebuilt; the clock device's run goes on either way.
            if run.polled.elapsed() >= SECONDARY_POLL {
                run.polled = Instant::now();
                let notices = run.output.poll_secondaries();
                if !notices.is_empty() {
                    // A device went or came back (the owner's, 2026-11-07:
                    // "the UI does nothing"): the list is read again and
                    // every page told, with what changed.
                    self.list_devices();
                    let mut push = self.setup_push();
                    if let Some(map) = push.as_object_mut() {
                        map.insert("notices".to_owned(), json!(notices));
                    }
                    self.broadcast(&push);
                }
                self.messages.extend(notices);
            }
            return;
        };
        self.output_faulted(fault);
    }

    /// A device came or went, or another default was chosen (the owner's,
    /// 2026-11-25: the SSL unplugged and plugged in again, and the UI did
    /// not follow): the list is read again and every page told, with what
    /// changed. App mode: a run on the system's default output (the Setup
    /// names none) whose default is now another device plays again on it
    /// from frame 0, as a run stopped by its device plays again when one is
    /// there ([`Self::retry_device`]); never a run that records.
    pub(in crate::host) fn watch_devices(&mut self) {
        if !matches!(self.backend, Backend::CoreAudio)
            || self.devices_looked.elapsed() < DEVICE_LOOK
        {
            return;
        }
        self.devices_looked = Instant::now();
        let Some(seen) = signal_audio::devices_seen() else {
            return;
        };
        match self.devices_seen.replace(seen.clone()) {
            Some(before) if before != seen => {}
            // The first look, or nothing changed.
            _ => return,
        }
        let (setup, _) = crate::devices::effective_setup(&self.setup, &self.local_dir());
        let before = std::mem::take(&mut self.devices);
        let playing_on = output_state(&before, &setup);
        self.list_devices();
        let mut notices = device_changes(&before, &self.devices);
        let now = output_state(&self.devices, &setup);
        if setup.output.is_none()
            && self.app.is_some()
            && self.run.is_some()
            && !self.recording
            && now != playing_on
            && ready_at(now.as_ref())
        {
            self.stop_app();
            let message = match self.play_app() {
                Ok(()) => format!(
                    "the output follows the system's default: playing again from frame 0 at {} Hz",
                    self.rate
                ),
                // The new default did not open (not ready yet, say): it
                // waits for the output as a run stopped by its device does
                // (the review of 3f07c04).
                Err(failure) => match self.wait_for_device() {
                    Some(waiting) => format!("{}; stopped, {waiting}", failure.message),
                    None => failure.message,
                },
            };
            if let Some(mode) = self.app.as_mut() {
                mode.message = Some(message.clone());
            }
            notices.push(message);
        }
        let mut push = self.setup_push();
        if let Some(map) = push.as_object_mut() {
            map.insert("notices".to_owned(), json!(notices));
        }
        self.broadcast(&push);
        self.messages.extend(notices);
    }

    /// The run's output stopped with `fault`: [`Self::check_output`]'s
    /// outcome in either mode.
    pub(in crate::host) fn output_faulted(&mut self, fault: String) {
        if self.app.is_some() {
            return self.output_failed(fault);
        }
        if let Some(run) = self.run.as_mut() {
            run.fault = Some(fault.clone());
            self.messages.push(fault);
        }
    }

    /// Why the audio system stopped the run's output stream, outside app
    /// mode (`signal ui`, `signal mcp` end the run with it); `None` while
    /// it plays.
    pub fn output_fault(&self) -> Option<&str> {
        self.run.as_ref().and_then(|run| run.fault.as_deref())
    }

    /// App mode: stops the run whose output failed with `fault`, and says so.
    fn output_failed(&mut self, fault: String) {
        self.stop_app();
        let message = match self.wait_for_device() {
            Some(waiting) => format!("{fault}; stopped, {waiting}"),
            None => format!("{fault}; stopped"),
        };
        self.messages.push(message.clone());
        if let Some(mode) = self.app.as_mut() {
            mode.message = Some(message);
        }
    }

    /// App mode with `plays`, switched on and not held: the run stopped by
    /// the device waits for its output ([`DEVICE_POLL`]); the output as it
    /// is now is noted. An output that is there (at any rate: the next run
    /// plays at it, ADR 0036) is tried once more at the next look, unless
    /// that try is what failed. Returns
    /// what the window says it waits for, or `None` when nothing waits.
    pub(in crate::host) fn wait_for_device(&mut self) -> Option<String> {
        let waits = self
            .app
            .as_ref()
            .is_some_and(|m| m.plays && m.opened && m.power.is_on() && !m.held);
        if !waits {
            return None;
        }
        self.list_devices();
        // The output the run opens: this project's devices.local.toml over
        // the Setup (the review of 4d37bf8), as `play_app` opens it.
        let (setup, _) = crate::devices::effective_setup(&self.setup, &self.local_dir());
        let seen = output_state(&self.devices, &setup);
        let ready = ready_at(seen.as_ref());
        let mode = self.app.as_mut()?;
        let once = ready && !mode.retrying;
        mode.device_wait = Some(DeviceWait {
            seen,
            probed: Instant::now(),
            once,
        });
        Some(if once {
            "Signal tries the output again in a moment".to_owned()
        } else if ready {
            "Signal tries again when the output or the project's files change".to_owned()
        } else {
            "Signal plays again once the output is there".to_owned()
        })
    }

    /// A run stopped by the device (app mode, `plays`): every
    /// [`DEVICE_POLL`] the device list is read again, on this thread. The
    /// project plays again from frame 0, at the output's rate (ADR 0036),
    /// once the output changed (a rate switched in Audio MIDI Setup, a
    /// device plugged in, another default) and is there, or once
    /// at the next look when [`DeviceWait::once`] says so. An output that
    /// did not change is not tried again. Nothing runs while it waits.
    pub(in crate::host) fn retry_device(&mut self) {
        let Some(mode) = self.app.as_mut() else {
            return;
        };
        let Some(wait) = mode.device_wait.as_mut() else {
            return;
        };
        if self.run.is_some() || !mode.power.is_on() || mode.held || !mode.opened {
            mode.device_wait = None;
            return;
        }
        // A retried run that played long enough was no flapping device.
        if mode.retried.is_some_and(|at| at.elapsed() >= DEVICE_STABLE) {
            mode.retries = 0;
            mode.retried = None;
        }
        // Backoff: each retry in a row doubles the wait (1, 2, 4, 8, 16 s).
        if wait.probed.elapsed() < DEVICE_POLL * (1 << mode.retries.min(4)) {
            return;
        }
        wait.probed = Instant::now();
        let (seen, once) = (wait.seen.clone(), wait.once);
        self.list_devices();
        let (setup, _) = crate::devices::effective_setup(&self.setup, &self.local_dir());
        let now = output_state(&self.devices, &setup);
        let changed = now != seen;
        if !once && !(changed && ready_at(now.as_ref())) {
            if let Some(wait) = self.app.as_mut().and_then(|m| m.device_wait.as_mut()) {
                wait.seen = now;
            }
            return;
        }
        if let Some(mode) = self.app.as_mut() {
            if mode.retries >= MAX_DEVICE_RETRIES {
                mode.device_wait = None;
                let message = format!(
                    "the output failed {MAX_DEVICE_RETRIES} times in a row; Signal stopped trying: restart the project (Project ▸ Restart from Files) or switch the power off and on"
                );
                mode.message = Some(message.clone());
                self.messages.push(message);
                return;
            }
            mode.retries += 1;
            mode.retried = Some(Instant::now());
            mode.retrying = true;
        }
        let result = self.play_app();
        if let Some(mode) = self.app.as_mut() {
            mode.retrying = false;
        }
        let message = match result {
            Ok(()) => format!(
                "the output runs at {} Hz: playing again from frame 0",
                self.rate
            ),
            Err(failure) => failure.message,
        };
        self.messages.push(message.clone());
        if let Some(mode) = self.app.as_mut() {
            mode.message = Some(message);
        }
    }
}
