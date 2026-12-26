//! The machine's sound system (ADR 0038 §4, §6, M4.1): where each role of
//! a project plays on this machine, and the writes that bind a role to
//! device channels. Control-thread code, outside the host's state: the
//! host (and Signal.app's [`crate::app::start`]) calls in.
//!
//! - **Where a binding lives:** the Setup's `[play.<role>]` (and
//!   `output_channels`, `main`'s short form) for every project ("all
//!   projects", scope `machine`), or the project folder's
//!   `devices.local.toml` for this project on this machine (scope
//!   `project`), merged over the Setup key by key. Neither is a project
//!   file: renders never read them and the plan never changes with them.
//! - **[`sound_system`]** resolves the merged bindings against the device
//!   inventory into a [`SoundSystem`] for `signal_output::route`: a role on
//!   the clock device, on another device (another clock, played through a
//!   clock adapter, ADR 0052), or on one that is absent.
//! - **[`route`] and [`unroute`]** are the protocol's `device.route` and
//!   `device.unroute` (`docs/ui-protocol.md`): they change the Setup in
//!   memory (the caller saves it and plays again) or write
//!   `devices.local.toml` (atomically, comments kept; the first write
//!   inside a git work tree appends `devices.local.toml` to the project
//!   folder's `.gitignore`, ADR 0038 §6).
//! - **Which folder:** a folder project's own; a `.signal` project's state
//!   folder outside it (`crate::local_state`, ADR 0038 §6's amendment of
//!   2026-11-01), which the host passes as `dir`.
//! - Routing `main` to another device moves the clock: `[output]` becomes
//!   that device (one clocked device in v1, ADR 0038 §8).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};
use signal_audio::{DeviceInfo, Direction, Resolution, labels, resolve};
use signal_output::{MAIN, Placement, Prefer, RoleBinding, SoundSystem};

use crate::setup::{PlayEntry, Setup};

mod edit;
mod local;
#[cfg(test)]
mod tests;

pub use edit::{Refused, Routed, Scope, route, unroute};
use local::merged_entry;
pub use local::{Local, LocalPlay, parse_local, read_local};

/// The machine file of a project folder (ADR 0038 §6): this project's
/// routing on this machine. Never a project file.
pub const LOCAL_FILE: &str = "devices.local.toml";

/// The line `.gitignore` gains (ADR 0038 §6).
const GITIGNORE_LINE: &str = "devices.local.toml";

/// The Setup with `devices.local.toml`'s overrides merged over its
/// `[play.<role>]` and `[capture.<role>]` key by key (ADR 0038 §6: local,
/// then the Setup, then the defaults). An override of `main`'s channels
/// replaces `output_channels`.
pub fn effective(setup: &Setup, local: &Local) -> Setup {
    let mut merged = setup.clone();
    for (role, over) in &local.capture {
        let base = merged.capture.get(role);
        let entry = merged_entry(over, base);
        if !entry.channels.is_empty() {
            merged.capture.insert(role.clone(), entry);
        }
    }
    for (role, over) in &local.play {
        let base = merged.play.get(role).cloned().or_else(|| {
            (role == MAIN).then(|| PlayEntry {
                channels: setup.output_channels.clone().unwrap_or_default(),
                ..PlayEntry::default()
            })
        });
        let entry = merged_entry(over, base.as_ref());
        if entry.channels.is_empty() {
            continue;
        }
        merged.play.insert(role.clone(), entry);
    }
    // `main` plays on the clock device: a device named for it is the clock
    // (ADR 0038 §8, one clocked device), here as for the machine's routes.
    if let Some(device) = merged.play.get_mut(MAIN).and_then(|e| e.device.take()) {
        merged.output = Some(device);
    }
    merged
}

/// The Setup merged with the project folder `dir`'s `devices.local.toml`,
/// and what did not read in it.
pub fn effective_setup(setup: &Setup, dir: &Path) -> (Setup, Vec<String>) {
    let (local, mut problems) = read_local(dir);
    let merged = effective(setup, &local);
    for role in local.play.keys() {
        if !merged.play.contains_key(role) && !(role == MAIN && merged.output_channels.is_some()) {
            problems.push(format!(
                "{LOCAL_FILE}: play.{role} has no channels here or in the Setup; ignored"
            ));
        }
    }
    for role in local.capture.keys() {
        if !merged.capture.contains_key(role) {
            problems.push(format!(
                "{LOCAL_FILE}: capture.{role} has no channels here or in the Setup; ignored"
            ));
        }
    }
    (merged, problems)
}

/// Whether the run must route several play sides (or a role the Setup
/// describes) rather than play its one sink as before.
pub fn routed(setup: &Setup, sides: &[signal_output::PlaySide]) -> bool {
    // ADR 0038 §5: a side of another layout than stereo is converted.
    sides.len() > 1 || !setup.play.is_empty() || sides.iter().any(|s| s.width != 2)
}

/// The clock device of `setup` in `devices`: the Setup's output, else the
/// system's default output.
pub fn clock_device<'a>(devices: &'a [DeviceInfo], setup: &Setup) -> Option<&'a DeviceInfo> {
    match &setup.output {
        Some(entry) => match resolve(devices, Direction::Output, &entry.to_ref()) {
            Resolution::Found(index) => devices.get(index),
            _ => None,
        },
        None => devices
            .iter()
            .find(|d| d.direction == Direction::Output && d.default),
    }
}

/// The sound system `setup` describes, its devices found in `devices`
/// (ADR 0038 §4, §8): `main` from `[play.main]`, else `output_channels`
/// (absent: channels 1 to its width, `signal_output::route`'s default);
/// every other role from `[play.<role>]`. A role naming no device, or the
/// clock device, plays on the clock device; another present output is
/// another clock, played through a clock adapter (ADR 0052); one not found
/// is absent.
pub fn sound_system(setup: &Setup, devices: &[DeviceInfo]) -> SoundSystem {
    let clock = clock_device(devices, setup);
    let mut roles = BTreeMap::new();
    if !setup.play.contains_key(MAIN)
        && let Some(channels) = &setup.output_channels
    {
        roles.insert(MAIN.to_owned(), RoleBinding::clock(channels.clone()));
    }
    for (role, entry) in &setup.play {
        let placement = match &entry.device {
            // `main` is on the clock device by definition ([`effective`]
            // makes a device named for it the clock).
            _ if role == MAIN => Placement::Clock,
            None => Placement::Clock,
            Some(device) => match resolve(devices, Direction::Output, &device.to_ref()) {
                Resolution::Found(index) => {
                    let found = devices.get(index);
                    let same = match (found, clock) {
                        (Some(a), Some(b)) => a.name == b.name && a.id == b.id,
                        _ => false,
                    };
                    if same {
                        Placement::Clock
                    } else {
                        // By its label, which tells same-named devices
                        // apart: two identical cards are two secondaries.
                        let label = labels(devices, Direction::Output)
                            .into_iter()
                            .find(|(i, _)| *i == index)
                            .map_or_else(|| device.name.clone(), |(_, label)| label);
                        Placement::Other(label)
                    }
                }
                Resolution::Missing { reason, .. } | Resolution::Ambiguous { reason, .. } => {
                    Placement::Missing(device.name.clone(), reason)
                }
            },
        };
        roles.insert(
            role.clone(),
            RoleBinding {
                placement,
                channels: entry.channels.clone(),
                layout: entry.layout.clone(),
                adapter: entry.adapter(),
                prefer: Prefer::from_name(entry.prefer.as_deref()),
            },
        );
    }
    SoundSystem { roles }
}

/// `setup.get`'s `play` (additive): every role the Setup binds, `main`'s
/// short form included, `{role: {channels, device}}`.
pub fn play_json(setup: &Setup) -> Value {
    let mut roles = serde_json::Map::new();
    if let Some(channels) = &setup.output_channels
        && !setup.play.contains_key(MAIN)
    {
        roles.insert(
            MAIN.to_owned(),
            json!({"channels": channels, "device": Value::Null, "short": true}),
        );
    }
    for (role, entry) in &setup.play {
        roles.insert(
            role.clone(),
            json!({"channels": entry.channels, "device": entry.device}),
        );
    }
    Value::Object(roles)
}

/// `setup.get`'s `setup.capture` (ADR 0038 §7, additive): every capture
/// role the Setup binds, `{role: {channels, device}}`.
pub fn capture_json(setup: &Setup) -> Value {
    let roles: serde_json::Map<String, Value> = setup
        .capture
        .iter()
        .map(|(role, entry)| {
            (
                role.clone(),
                json!({"channels": entry.channels, "device": entry.device}),
            )
        })
        .collect();
    Value::Object(roles)
}

/// `setup.get`'s `local` (additive): `devices.local.toml`'s overrides of
/// the project folder `dir`, `{play: {role: {channels, device}}, capture:
/// {…}, problems}`.
pub fn local_json(dir: &Path) -> Value {
    let (local, problems) = read_local(dir);
    let tables = |section: &BTreeMap<String, LocalPlay>| -> serde_json::Map<String, Value> {
        section
            .iter()
            .map(|(role, l)| {
                (
                    role.clone(),
                    json!({"channels": l.channels, "device": l.device}),
                )
            })
            .collect()
    };
    json!({"file": LOCAL_FILE, "play": tables(&local.play), "capture": tables(&local.capture), "problems": problems})
}
