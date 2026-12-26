//! The machine Setup (ADR 0009): which devices, buffer and output channels
//! this machine plays a project with, the last project folder and the
//! window's size, the real-time wake policy (M2.7-1; edited in the
//! interface setup page since M2.8-4), and advanced keys not in the dialog:
//! the workers' computation (M2.7-1) and the GPU devices (M2.7-2). One TOML file (`docs/project-format.md`, "Setup"), never
//! part of a project. Reading it never fails: what is unknown or invalid is
//! reported and replaced by its default. Writing it is atomic.
//!
//! Also the interface dialog's checks that need no window (M2.5; shared with
//! the UI protocol's `setup.*`, M2.8-1): [`channels`], [`capabilities`],
//! [`rate_check`] and [`found`], which finds a chosen device by identity.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use signal_audio::{
    BufferRequest, DeviceInfo, DeviceRef, Direction, Resolution, choose_output, resolve,
};
use signal_engine::{Computation, RtPolicy};

mod entries;
mod file;

use entries::play_entry;
pub use entries::{AdapterValue, DeviceEntry, GpuDevices, PlayEntry, adapter_of};
pub use file::SetupFile;

/// The file's format version.
pub const VERSION: i64 = 1;

/// How the problem of a key kept as written ends ([`SetupFile`]): a problem
/// that does not drops something the file held.
const KEPT: &str = "; kept in the file, not used";

/// The buffer requested without a Setup, in frames.
pub const DEFAULT_BUFFER: u32 = 128;

/// The window's size, in points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Window {
    /// Its width.
    pub width: f32,
    /// Its height.
    pub height: f32,
}

/// The machine Setup.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    /// The output device; the system's default output without one.
    pub output: Option<DeviceEntry>,
    /// The input device, metered only; no input without one.
    pub input: Option<DeviceEntry>,
    /// The buffer to request, in frames, when Signal is the output's only
    /// client (ADR 0036: a device that runs for another app keeps its own).
    pub buffer: u32,
    /// `buffer = "device"` (ADR 0036): never request a buffer, follow the
    /// device's current one; [`buffer`](Setup::buffer) is then the default.
    pub buffer_device: bool,
    /// "CPU workers": the threads a block runs on, the audio thread
    /// included (`EngineConfig::threads`; 1: no worker threads); `None` is
    /// auto, one per performance core. A machine setting, never a project's.
    pub cpu_workers: Option<u32>,
    /// The device channel (from 1) of each sink channel; sink channel *i* on
    /// device channel *i* without it. The short form of `[play.main]`'s
    /// channels (ADR 0038 §4).
    pub output_channels: Option<Vec<u16>>,
    /// ADR 0038 §4 (M4.1): the roles this machine plays, by role
    /// (`[play.<role>]`); a role not here is not heard (`main` plays on
    /// `output_channels`, else channels 1 to its width).
    pub play: BTreeMap<String, PlayEntry>,
    /// ADR 0038 §4, §7: where each capture role reads on this machine, by
    /// role (`[capture.<role>]`: its input `device`, the Setup's `input`
    /// or the system default input without one, and its input `channels`
    /// from 1). A role not here captures `main`'s; `main` not here, the
    /// default input's channels 1 to its width.
    pub capture: BTreeMap<String, PlayEntry>,
    /// The last project folder opened.
    pub last_project: Option<PathBuf>,
    /// The window's size when last closed.
    pub window: Option<Window>,
    /// How idle worker threads wait and are woken (`rt_policy`, M2.7-1,
    /// `docs/realtime-rules.md` "Wake policies"); the interface setup page
    /// edits it (`setup.apply`'s `rtPolicy`, M2.8-4). A machine setting; it
    /// never changes the output.
    pub rt_policy: RtPolicy,
    /// Advanced, not in the dialog: the workers' time-constraint
    /// computation, a fraction of the device period (`rt_computation`).
    pub rt_computation: Computation,
    /// Advanced, not edited in the dialog (M2.7-2): the GPU adapters GPU-backed
    /// modules may use (`gpu_devices`: `"all"`, or a list of ids or indices).
    pub gpu_devices: GpuDevices,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup {
            output: None,
            input: None,
            buffer: DEFAULT_BUFFER,
            buffer_device: false,
            cpu_workers: None,
            output_channels: None,
            play: BTreeMap::new(),
            capture: BTreeMap::new(),
            last_project: None,
            window: None,
            rt_policy: RtPolicy::default(),
            rt_computation: Computation::DEFAULT,
            gpu_devices: GpuDevices::All,
        }
    }
}

/// The file as written.
#[derive(Serialize)]
struct File<'a> {
    version: i64,
    /// A number of frames, or `"device"`.
    buffer: toml::Value,
    /// `"auto"` or a number of threads.
    cpu_workers: toml::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_channels: Option<&'a [u16]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<&'a DeviceEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input: Option<&'a DeviceEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window: Option<Window>,
    /// Written only when not the default, so a Setup that never set them
    /// stays as it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    rt_policy: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rt_computation: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gpu_devices: Option<&'a [String]>,
    /// Last: TOML writes tables after the plain keys.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    play: &'a BTreeMap<String, PlayEntry>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    capture: &'a BTreeMap<String, PlayEntry>,
}

/// `gpu_devices`: `"all"`, or a list of adapter ids (strings) or indices.
fn gpu_devices(value: &toml::Value) -> Option<GpuDevices> {
    match value {
        toml::Value::String(all) if all == "all" => Some(GpuDevices::All),
        toml::Value::Array(entries) => entries
            .iter()
            .map(|entry| match entry {
                toml::Value::String(id) if !id.is_empty() => Some(id.clone()),
                toml::Value::Integer(index) if *index >= 0 => Some(index.to_string()),
                _ => None,
            })
            .collect::<Option<Vec<String>>>()
            .map(GpuDevices::Only),
        _ => None,
    }
}

/// Where the Setup lives: `--setup`, else `SIGNAL_SETUP`, else
/// `~/Library/Application Support/Signal/setup.toml`.
pub fn setup_path(
    flag: Option<&Path>,
    env: Option<OsString>,
    home: Option<OsString>,
) -> Result<PathBuf, String> {
    if let Some(flag) = flag {
        return Ok(flag.to_owned());
    }
    if let Some(env) = env.filter(|e| !e.is_empty()) {
        return Ok(PathBuf::from(env));
    }
    match home.filter(|h| !h.is_empty()) {
        Some(home) => Ok(PathBuf::from(home).join("Library/Application Support/Signal/setup.toml")),
        None => Err("HOME is not set; give the Setup file with --setup or SIGNAL_SETUP".to_owned()),
    }
}

impl Setup {
    /// The buffer the drivers are asked for (ADR 0036): the frames, or the
    /// device's own with `buffer = "device"`.
    pub fn buffer_request(&self) -> BufferRequest {
        if self.buffer_device {
            BufferRequest::Device
        } else {
            BufferRequest::Frames(self.buffer)
        }
    }

    /// Reads the Setup at `path`: a missing file is the default; anything
    /// that does not read is reported (one reason per problem) and replaced
    /// by its default.
    pub fn load(path: &Path) -> (Setup, Vec<String>) {
        match fs::read_to_string(path) {
            Ok(text) => Setup::parse(&text, path),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Setup::default(), Vec::new()),
            Err(error) => (
                Setup::default(),
                vec![format!(
                    "{}: {error}; using the default Setup",
                    path.display()
                )],
            ),
        }
    }

    /// [`load`](Setup::load) of the text of `path`.
    pub fn parse(text: &str, path: &Path) -> (Setup, Vec<String>) {
        let (setup, problems, _) = Setup::read_text(text, path);
        (setup, problems)
    }

    /// [`parse`](Setup::parse), with the top-level keys this build does not
    /// know (each also one of the problems), as written.
    fn read_text(text: &str, path: &Path) -> (Setup, Vec<String>, toml::Table) {
        let file = path.display();
        let mut setup = Setup::default();
        let mut problems = Vec::new();
        let mut unknown = toml::Table::new();
        let table = match text.parse::<toml::Table>() {
            Ok(table) => table,
            Err(error) => {
                let reason = error.to_string();
                problems.push(format!(
                    "{file}: not valid TOML ({}); using the default Setup",
                    reason.trim()
                ));
                return (setup, problems, unknown);
            }
        };
        if let Some(version) = table.get("version")
            && version.as_integer() != Some(VERSION)
        {
            problems.push(format!(
                "{file}: version {version} is not {VERSION}; using the default Setup"
            ));
            return (setup, problems, unknown);
        }
        for (key, value) in table {
            let mut bad = |reason: String| {
                problems.push(format!("{file}: {key}: {reason}; using the default"));
            };
            match key.as_str() {
                "version" => {}
                "buffer" => match value {
                    toml::Value::String(device) if device == "device" => {
                        setup.buffer_device = true;
                    }
                    toml::Value::Integer(frames) => match u32::try_from(frames) {
                        Ok(frames) if frames > 0 => setup.buffer = frames,
                        _ => bad("must be at least 1 frame, or \"device\"".to_owned()),
                    },
                    _ => bad("must be a number of frames, or \"device\"".to_owned()),
                },
                "cpu_workers" => match value {
                    toml::Value::String(text) if text == "auto" => setup.cpu_workers = None,
                    toml::Value::Integer(n) if n >= 1 => match u32::try_from(n) {
                        Ok(n) => setup.cpu_workers = Some(n),
                        Err(error) => bad(error.to_string()),
                    },
                    _ => bad("must be \"auto\" or a number of at least 1".to_owned()),
                },
                "output_channels" => match value.try_into::<Vec<u16>>() {
                    Ok(channels) if channels.contains(&0) => {
                        bad("device channels count from 1".to_owned())
                    }
                    Ok(channels) => setup.output_channels = Some(channels),
                    Err(error) => bad(error.to_string()),
                },
                "last_project" => match value.try_into::<String>() {
                    Ok(dir) => setup.last_project = Some(PathBuf::from(dir)),
                    Err(error) => bad(error.to_string()),
                },
                "output" | "input" => match value.try_into::<DeviceEntry>() {
                    Ok(device) if device.name.is_empty() => bad("the name is empty".to_owned()),
                    Ok(device) if key == "output" => setup.output = Some(device),
                    Ok(device) => setup.input = Some(device),
                    Err(error) => bad(error.to_string()),
                },
                "window" => match value.try_into::<Window>() {
                    Ok(w)
                        if w.width.is_finite()
                            && w.height.is_finite()
                            && w.width > 0.0
                            && w.height > 0.0 =>
                    {
                        setup.window = Some(w);
                    }
                    Ok(_) => bad("width and height must be positive".to_owned()),
                    Err(error) => bad(error.to_string()),
                },
                "rt_policy" => match value.as_str().and_then(RtPolicy::from_name) {
                    Some(policy) => setup.rt_policy = policy,
                    None => {
                        let names: Vec<&str> = RtPolicy::ALL.iter().map(|p| p.name()).collect();
                        bad(format!("must be one of {}", names.join(", ")));
                    }
                },
                "rt_computation" => match value
                    .as_float()
                    .or_else(|| value.as_integer().map(|n| n as f64))
                    .and_then(Computation::from_fraction)
                {
                    Some(computation) => setup.rt_computation = computation,
                    None => {
                        bad("must be a fraction of the period above 0 and at most 1".to_owned())
                    }
                },
                "play" => match value {
                    toml::Value::Table(roles) => {
                        for (role, entry) in roles {
                            if !signal_project::device::valid_role(&role) {
                                problems.push(format!(
                                    "{file}: play.{role}: a role is [a-z][a-z0-9_]*; ignored"
                                ));
                                continue;
                            }
                            match play_entry(entry) {
                                Ok(entry) => {
                                    setup.play.insert(role, entry);
                                }
                                Err(reason) => problems
                                    .push(format!("{file}: play.{role}: {reason}; ignored")),
                            }
                        }
                    }
                    _ => bad("must be tables [play.<role>]".to_owned()),
                },
                "capture" => match value {
                    toml::Value::Table(roles) => {
                        for (role, entry) in roles {
                            if !signal_project::device::valid_role(&role) {
                                problems.push(format!(
                                    "{file}: capture.{role}: a role is [a-z][a-z0-9_]*; ignored"
                                ));
                                continue;
                            }
                            match play_entry(entry) {
                                Ok(entry) => {
                                    setup.capture.insert(role, entry);
                                }
                                Err(reason) => problems
                                    .push(format!("{file}: capture.{role}: {reason}; ignored")),
                            }
                        }
                    }
                    _ => bad("must be tables [capture.<role>]".to_owned()),
                },
                "gpu_devices" => match gpu_devices(&value) {
                    Some(selection) => setup.gpu_devices = selection,
                    None => bad(
                        "must be \"all\" or a list of GPU adapter ids or indices (`signal devices --compute`)"
                            .to_owned(),
                    ),
                },
                // Kept as written, and written back by every save
                // ([`SetupFile`]): a newer build's key survives this one.
                _ => {
                    problems.push(format!(
                        "{file}: unknown key '{key}'{KEPT}"
                    ));
                    unknown.insert(key.clone(), value);
                }
            }
        }
        (setup, problems, unknown)
    }

    /// The Setup as TOML.
    pub fn to_toml(&self) -> String {
        let file = File {
            version: VERSION,
            buffer: if self.buffer_device {
                toml::Value::String("device".to_owned())
            } else {
                toml::Value::Integer(i64::from(self.buffer))
            },
            cpu_workers: match self.cpu_workers {
                Some(n) => toml::Value::Integer(i64::from(n)),
                None => toml::Value::String("auto".to_owned()),
            },
            output_channels: self.output_channels.as_deref(),
            last_project: self.last_project.as_ref().map(|p| p.display().to_string()),
            output: self.output.as_ref(),
            input: self.input.as_ref(),
            window: self.window,
            rt_policy: (self.rt_policy != RtPolicy::default()).then(|| self.rt_policy.name()),
            rt_computation: (self.rt_computation != Computation::DEFAULT)
                .then(|| self.rt_computation.fraction()),
            gpu_devices: match &self.gpu_devices {
                GpuDevices::All => None,
                GpuDevices::Only(entries) => Some(entries),
            },
            play: &self.play,
            capture: &self.capture,
        };
        toml::to_string(&file).unwrap_or_default()
    }

    /// Writes the Setup to `path` atomically: to a staging file of this
    /// writer's beside it, synced, then renamed over it
    /// ([`signal_project::transaction::write_atomic`], ADR 0040). A failure
    /// leaves the old file as it was.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        signal_project::transaction::write_atomic(path, self.to_toml().as_bytes())
    }
}

/// The dialog's choice of an output or input device.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    /// The saved device is not found (missing or ambiguous), for this reason.
    Unresolved(String),
    /// No device: the system's default output, or no input.
    Unset,
    /// This device.
    Device(DeviceRef),
}

/// `wanted` in `devices`: the device as listed now, or why it is not there.
/// A device is found by its identity, never by its place in the list.
pub fn found(devices: &[DeviceInfo], direction: Direction, wanted: &DeviceRef) -> Choice {
    match resolve(devices, direction, wanted) {
        Resolution::Found(index) => match devices.get(index) {
            Some(device) => Choice::Device(DeviceRef::of(device)),
            None => Choice::Unresolved("the device list changed".to_owned()),
        },
        Resolution::Missing { reason, .. } | Resolution::Ambiguous { reason, .. } => {
            Choice::Unresolved(reason)
        }
    }
}

/// `1, 2` as device channels; empty for none.
pub fn channels(text: &str) -> Result<Option<Vec<u16>>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    text.split(',')
        .map(|c| match c.trim().parse::<u16>() {
            Ok(n) if n > 0 => Ok(n),
            _ => Err(format!("'{}' is not a device channel (1, 2, …)", c.trim())),
        })
        .collect::<Result<Vec<u16>, String>>()
        .map(Some)
}

/// What the dialog shows for an output: one line per configuration
/// (channels, rates, format, buffer sizes).
pub fn capabilities(device: &DeviceInfo) -> Vec<String> {
    device
        .configs
        .iter()
        .map(|c| {
            let rates = if c.min_rate == c.max_rate {
                format!("{} Hz", c.min_rate)
            } else {
                format!("{}-{} Hz", c.min_rate, c.max_rate)
            };
            let buffer = c.buffer.map_or("buffer unknown".to_owned(), |(a, b)| {
                format!("buffer {a}-{b} frames")
            });
            format!(
                "{} channels, {rates}, {}, {buffer}",
                c.channels, c.sample_format
            )
        })
        .collect()
}

/// Whether the output runs the project's `rate` with `buffer`: the line the
/// dialog shows, or the refusal (which says which rates it supports).
pub fn rate_check(device: &DeviceInfo, rate: u32, buffer: u32) -> Result<String, String> {
    choose_output(device, rate, buffer, 1)
        .map(|_| format!("The project's {rate} Hz is supported."))
        .map_err(|error| error.to_string())
}
