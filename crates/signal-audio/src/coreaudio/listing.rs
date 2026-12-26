//! The devices CoreAudio lists: found, named and read.

use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{Device, SupportedBufferSize};

use super::{MATCH_ATTEMPTS, host_error, name_of};
use crate::config::{AudioError, ConfigRange, DeviceInfo, Direction};
use crate::device_props;
use crate::join::{BufferRequest, DeviceState, plan_join};
use crate::rt_thread::{self, Workgroup};
use crate::scheduling::{DeviceMatch, match_device};

fn ranges(configs: impl Iterator<Item = cpal::SupportedStreamConfigRange>) -> Vec<ConfigRange> {
    configs
        .map(|c| ConfigRange {
            channels: c.channels(),
            min_rate: c.min_sample_rate(),
            max_rate: c.max_sample_rate(),
            buffer: match *c.buffer_size() {
                SupportedBufferSize::Range { min, max } => Some((min, max)),
                SupportedBufferSize::Unknown => None,
            },
            sample_format: c.sample_format().to_string(),
        })
        .collect()
}

pub(super) fn id_of(device: &Device) -> Option<String> {
    device.id().ok().map(|id| id.to_string())
}

/// The rate `device` runs at now, as cpal reads it without our `unsafe`: the
/// rate of its current stream format (`kAudioDevicePropertyStreamFormat`),
/// which follows the nominal rate Audio MIDI Setup shows. `None` when it
/// cannot be read, among them a device whose format is neither f32 nor i16
/// (cpal refuses those): a recovery takes such a device as ready.
pub(super) fn current_rate(device: &Device, direction: Direction) -> Option<u32> {
    let config = match direction {
        Direction::Output => device.default_output_config(),
        Direction::Input => device.default_input_config(),
    };
    config.ok().map(|c| c.sample_rate())
}

/// `device` as plain data. `default` is the default device's id, or its name
/// when it has none.
pub(super) fn info(
    device: &Device,
    direction: Direction,
    default: Option<&str>,
) -> Result<DeviceInfo, AudioError> {
    let name = name_of(device)?;
    let configs = match direction {
        Direction::Output => ranges(device.supported_output_configs().map_err(host_error)?),
        Direction::Input => ranges(device.supported_input_configs().map_err(host_error)?),
    };
    let id = id_of(device);
    let key = id.as_deref().unwrap_or(name.as_str());
    Ok(DeviceInfo {
        default: default == Some(key),
        rate: current_rate(device, direction),
        name,
        id,
        direction,
        configs,
    })
}

/// The output and input devices, with their supported configurations.
pub fn devices() -> Result<Vec<DeviceInfo>, AudioError> {
    let host = cpal::default_host();
    let key = |d: Device| id_of(&d).or_else(|| name_of(&d).ok());
    let default_out = host.default_output_device().and_then(key);
    let default_in = host.default_input_device().and_then(key);
    let mut list = Vec::new();
    for device in host.output_devices().map_err(host_error)? {
        list.push(info(&device, Direction::Output, default_out.as_deref())?);
    }
    for device in host.input_devices().map_err(host_error)? {
        list.push(info(&device, Direction::Input, default_in.as_deref())?);
    }
    Ok(list)
}

/// The device list as it looks now, cheaply: the system's device objects
/// and the default output's and input's ids. It differs when a device came
/// or went or another default was chosen, without [`devices`]' reading of
/// every device's configurations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevicesSeen {
    objects: Vec<u32>,
    pub(super) output: Option<String>,
    pub(super) input: Option<String>,
}

/// The device list's look now ([`DevicesSeen`]); `None` when the system's
/// list cannot be read.
pub fn devices_seen() -> Option<DevicesSeen> {
    let host = cpal::default_host();
    let key = |d: Device| id_of(&d).or_else(|| name_of(&d).ok());
    Some(DevicesSeen {
        objects: rt_thread::device_ids().ok()?,
        output: host.default_output_device().and_then(key),
        input: host.default_input_device().and_then(key),
    })
}

/// Which device to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceSelector {
    /// The system's default device of the direction.
    Default,
    /// The first device of this name (`signal play --device`).
    Name(String),
    /// The device of this id ([`DeviceInfo::id`]).
    Id(String),
}

pub(super) fn find(direction: Direction, selector: &DeviceSelector) -> Result<Device, AudioError> {
    let host = cpal::default_host();
    let all = || match direction {
        Direction::Output => host.output_devices().map_err(host_error),
        Direction::Input => host.input_devices().map_err(host_error),
    };
    let device = match selector {
        DeviceSelector::Default => match direction {
            Direction::Output => host.default_output_device(),
            Direction::Input => host.default_input_device(),
        },
        DeviceSelector::Name(wanted) => all()?.find(|d| name_of(d).is_ok_and(|n| n == *wanted)),
        DeviceSelector::Id(wanted) => all()?.find(|d| id_of(d).as_deref() == Some(wanted)),
    };
    let Some(device) = device else {
        return Err(AudioError::NoDevice {
            direction,
            name: match selector {
                DeviceSelector::Default => None,
                DeviceSelector::Name(s) | DeviceSelector::Id(s) => Some(s.clone()),
            },
            available: all()?.filter_map(|d| name_of(&d).ok()).collect(),
        });
    };
    Ok(device)
}

/// The output device `selector` names: its name and the rate it runs at now
/// (`None` when that cannot be read). Read again on each call, so a device
/// switched in Audio MIDI Setup, or plugged in, is seen.
pub fn output_rate(selector: &DeviceSelector) -> Result<(String, Option<u32>), AudioError> {
    let device = find(Direction::Output, selector)?;
    Ok((name_of(&device)?, current_rate(&device, Direction::Output)))
}

/// The CoreAudio object of `device`: found by its position in the system's
/// device list, which cpal lists in the same order (`match_device`), or why
/// there is none.
pub(super) fn object_of(device: &Device) -> Result<u32, String> {
    let id = id_of(device).ok_or_else(|| "the device has no id".to_owned())?;
    object_by_id(&id)
}

/// The CoreAudio object of the device whose cpal id is `id` (as
/// [`object_of`]).
pub(super) fn object_by_id(id: &str) -> Result<u32, String> {
    let id = id.to_owned();
    let host = cpal::default_host();
    for _ in 0..MATCH_ATTEMPTS {
        let before = rt_thread::device_ids()?;
        let ids: Vec<Option<String>> = host
            .devices()
            .map_err(|e| e.to_string())?
            .map(|d| id_of(&d))
            .collect();
        let after = rt_thread::device_ids()?;
        match match_device(&before, &ids, &after, &id) {
            Ok(object) => return Ok(object),
            Err(DeviceMatch::Changed) => continue,
            Err(absent) => return Err(absent.to_string()),
        }
    }
    Err(DeviceMatch::Changed.to_string())
}

/// The I/O workgroup of `device`, or why there is none.
pub(super) fn workgroup_of(device: &Device) -> Result<Workgroup, String> {
    rt_thread::device_workgroup(object_of(device)?)
}

/// How long [`state_of`] waits for a device that runs for this process to
/// stop (Signal's own stream, just stopped), so that it is not taken for
/// another app's.
const OWN_STOP_WAIT: Duration = Duration::from_millis(100);

/// `device`'s shared state (ADR 0036), read now; all unknown when its
/// CoreAudio object is not found. A device that runs for this process is
/// read again for up to [`OWN_STOP_WAIT`] until it no longer does (measured
/// on BlackHole 64ch, 2026-10-23: it reads stopped at once after
/// [`CoreAudioDriver::stop`]); one that still does then (Signal's input on
/// it) is taken as in use.
pub(super) fn state_of(device: &Device) -> DeviceState {
    let Ok(object) = object_of(device) else {
        return DeviceState::default();
    };
    let deadline = Instant::now() + OWN_STOP_WAIT;
    loop {
        let state = device_props::state(object);
        if state.running_here != Some(true) || Instant::now() >= deadline {
            return state;
        }
        thread::sleep(Duration::from_millis(5));
    }
}

/// The shared state of the device `selector` names, read now (ADR 0036):
/// whether it runs for any process, its buffer and its nominal rate.
pub fn device_state(
    direction: Direction,
    selector: &DeviceSelector,
) -> Result<DeviceState, AudioError> {
    Ok(state_of(&find(direction, selector)?))
}

/// The physical format of the device `selector` names, as cpal reads it on
/// the device object (ADR 0036's measurements); `None` when it does not
/// read.
pub fn physical_format(
    direction: Direction,
    selector: &DeviceSelector,
) -> Result<Option<device_props::PhysicalFormat>, AudioError> {
    let device = find(direction, selector)?;
    Ok(object_of(&device)
        .ok()
        .and_then(device_props::physical_format))
}

/// The frames per callback the output device `selector` names would run at
/// with the buffer `request`, decided now ([`plan_join`]): what a run sizes
/// its engine for before the driver is opened.
pub fn output_period(selector: &DeviceSelector, request: BufferRequest) -> Result<u32, AudioError> {
    let device = find(Direction::Output, selector)?;
    Ok(plan_join(request, &state_of(&device)).period)
}

/// The rate a live run on the output device `selector` names plays at (the
/// owner's decision of 2026-10-23, ADR 0036): the device's clock is the
/// run's, so its current rate, never switched; `project_rate` (the
/// project's `sample_rate`, the rate of its renders) only when the device's
/// cannot be read. With the device's name.
pub fn live_rate(
    selector: &DeviceSelector,
    project_rate: u32,
) -> Result<(String, u32), AudioError> {
    let device = find(Direction::Output, selector)?;
    let rate = state_of(&device)
        .rate
        .or_else(|| current_rate(&device, Direction::Output))
        .unwrap_or(project_rate);
    Ok((name_of(&device)?, rate))
}
