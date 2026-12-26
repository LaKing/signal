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

/// The file's format version.
pub const VERSION: i64 = 1;

/// How the problem of a key kept as written ends ([`SetupFile`]): a problem
/// that does not drops something the file held.
const KEPT: &str = "; kept in the file, not used";

/// The buffer requested without a Setup, in frames.
pub const DEFAULT_BUFFER: u32 = 128;

/// A device as the Setup names it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceEntry {
    /// Its name.
    pub name: String,
    /// Its stable identifier, when the audio system reports one. A saved id
    /// is the device: no other device is taken for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Its channels and rates when chosen, which tell same-named devices
    /// apart when there is no id.
    #[serde(default)]
    pub signature: String,
}

impl DeviceEntry {
    /// The entry for a [`DeviceRef`].
    pub fn from_ref(device: DeviceRef) -> DeviceEntry {
        DeviceEntry {
            name: device.name,
            id: device.id,
            signature: device.signature,
        }
    }

    /// The [`DeviceRef`] to find it with.
    pub fn to_ref(&self) -> DeviceRef {
        DeviceRef {
            name: self.name.clone(),
            id: self.id.clone(),
            signature: self.signature.clone(),
        }
    }
}

/// ADR 0038 §4 (M4.1): where a role plays on this machine, `[play.<role>]`:
/// its device (the clock device, the Setup's `output`, without one), its
/// device channels from 1 in its layout's channel order, its layout (else
/// its channel count's), its adapter (ADR 0038 §5.6) and `prefer`. `main`'s
/// short form stays `output_channels`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayEntry {
    /// Its device channels, from 1 (none for a role bound below instead).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<u16>,
    /// ADR 0057 §2: a `dmx` role's Art-Net node, `IP[:PORT][/UNIVERSE]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artnet: Option<String>,
    /// ADR 0057 §1: an `osc` role's listening address, `IP:PORT`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osc: Option<String>,
    /// ADR 0057 §3: a `midi` role's sources, by a part of their names
    /// (`*`: every source).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub midi: Option<String>,
    /// Its device; the clock device without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceEntry>,
    /// Its layout (`stereo`, `5.1`, …); its channel count's without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    /// Its adapter, as written ([`adapter_of`] reads it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<AdapterValue>,
    /// `"author"` or `"adapter"` (ADR 0038 §5.4): which of a role's
    /// versions plays. One version per role is built, so both play it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefer: Option<String>,
}

impl PlayEntry {
    /// The entry for `channels` on `device`, keeping `old`'s adapter and
    /// `prefer`, and its layout while it has as many channels.
    pub fn rebound(
        old: Option<&PlayEntry>,
        channels: Vec<u16>,
        device: Option<DeviceEntry>,
    ) -> PlayEntry {
        let layout = old.and_then(|o| o.layout.clone()).filter(|l| {
            signal_output::layouts::layout_channels(l).is_some_and(|c| c.len() == channels.len())
        });
        PlayEntry {
            channels,
            device,
            layout,
            adapter: old.and_then(|o| o.adapter.clone()),
            prefer: old.and_then(|o| o.prefer.clone()),
            artnet: old.and_then(|o| o.artnet.clone()),
            osc: old.and_then(|o| o.osc.clone()),
            midi: old.and_then(|o| o.midi.clone()),
        }
    }

    /// Its adapter (the default, `itu`, without one).
    pub fn adapter(&self) -> signal_output::layouts::Adapter {
        self.adapter
            .as_ref()
            .and_then(|a| adapter_of(&a.0).ok())
            .unwrap_or_default()
    }
}

/// An `adapter` value as written (a table, or a list of `matrix` tables),
/// kept to be written back as it was.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AdapterValue(pub toml::Value);

// A value read from TOML: NaN cannot be written there, so it is equal to itself.
impl Eq for AdapterValue {}

/// ADR 0038 §5.6: an `adapter` value read: `{ kind = "itu", lfe = "off" |
/// <dB>, trim = <dB> }` (the default kind), `{ kind = "direct" }`, or
/// `{ kind = "matrix", from = "<layout>", rows = { <target> = { <source> =
/// <coefficient> } }, lfe, trim }`, several of the last as a list (one per
/// `from`); or why it does not read.
pub fn adapter_of(value: &toml::Value) -> Result<signal_output::layouts::Adapter, String> {
    use signal_output::layouts::{Adapter, layout_channels};
    let tables: Vec<&toml::Table> = match value {
        toml::Value::Table(table) => vec![table],
        toml::Value::Array(items) => items
            .iter()
            .map(|i| {
                i.as_table()
                    .ok_or("a list of tables (one matrix per `from`)")
            })
            .collect::<Result<_, _>>()?,
        _ => return Err("a table (`{ lfe = -10 }`, `{ kind = \"direct\" }`, …)".to_owned()),
    };
    let number = |v: &toml::Value| v.as_float().or_else(|| v.as_integer().map(|i| i as f64));
    let mut lfe = None;
    let mut trim = 0.0;
    let mut rows = std::collections::BTreeMap::new();
    let mut kind_seen = None;
    for table in &tables {
        let kind = table.get("kind").map_or(Some("itu"), toml::Value::as_str);
        let kind = kind.ok_or("kind is \"itu\", \"direct\" or \"matrix\"")?;
        if !matches!(kind, "itu" | "direct" | "matrix") {
            return Err(format!(
                "kind `{kind}` is \"itu\", \"direct\" or \"matrix\""
            ));
        }
        if tables.len() > 1 && kind != "matrix" {
            return Err("a list holds `matrix` adapters only".to_owned());
        }
        kind_seen = Some(kind);
        for (key, v) in table.iter() {
            match key.as_str() {
                "kind" => {}
                "lfe" if kind != "direct" => {
                    lfe = match v.as_str() {
                        Some("off") => None,
                        Some(other) => return Err(format!("lfe is \"off\" or dB, not `{other}`")),
                        None => Some(
                            number(v)
                                .filter(|x| x.is_finite())
                                .ok_or("lfe is \"off\" or dB")?,
                        ),
                    }
                }
                "trim" if kind != "direct" => {
                    trim = number(v).filter(|x| x.is_finite()).ok_or("trim is in dB")?;
                }
                "from" | "rows" if kind == "matrix" => {}
                other => return Err(format!("unknown key `{other}` for a `{kind}` adapter")),
            }
        }
        if kind == "matrix" {
            let from = table
                .get("from")
                .and_then(toml::Value::as_str)
                .filter(|f| layout_channels(f).is_some())
                .ok_or("a matrix names its source layout: from = \"5.1\"")?;
            let named = table
                .get("rows")
                .and_then(toml::Value::as_table)
                .ok_or("a matrix has rows = { <channel> = { <channel> = <coefficient> } }")?;
            let mut by_target = std::collections::BTreeMap::new();
            for (target, row) in named {
                let row = row
                    .as_table()
                    .ok_or("each row is a table of coefficients")?;
                let mut by_source = std::collections::BTreeMap::new();
                for (source, c) in row {
                    let c = number(c)
                        .filter(|x| x.is_finite())
                        .ok_or_else(|| format!("{target}.{source} is not a finite number"))?;
                    by_source.insert(source.clone(), c);
                }
                by_target.insert(target.clone(), by_source);
            }
            if rows.insert(from.to_owned(), by_target).is_some() {
                return Err(format!("two matrices from {from}"));
            }
        }
    }
    Ok(match kind_seen {
        Some("direct") => Adapter::Direct,
        Some("matrix") => Adapter::Matrix { rows, lfe, trim },
        _ => Adapter::Itu { lfe, trim },
    })
}

/// The keys of a `[play.<role>]` table this version reads.
const PLAY_KEYS: [&str; 8] = [
    "channels", "device", "layout", "adapter", "prefer", "artnet", "osc", "midi",
];

/// A `[play.<role>]` table, or why it does not read.
fn play_entry(value: toml::Value) -> Result<PlayEntry, String> {
    let toml::Value::Table(table) = value else {
        return Err("must be a table (`channels = [3, 4]`, optional `device`)".to_owned());
    };
    let mut entry = PlayEntry::default();
    for (key, value) in table {
        match key.as_str() {
            "channels" => match value.try_into::<Vec<u16>>() {
                Ok(channels) if channels.is_empty() => {
                    return Err("channels is empty".to_owned());
                }
                Ok(channels) if channels.contains(&0) => {
                    return Err("device channels count from 1".to_owned());
                }
                Ok(channels) => entry.channels = channels,
                Err(error) => return Err(format!("channels: {error}")),
            },
            "device" => match value.try_into::<DeviceEntry>() {
                Ok(device) if device.name.is_empty() => {
                    return Err("the device's name is empty".to_owned());
                }
                Ok(device) => entry.device = Some(device),
                Err(error) => return Err(format!("device: {error}")),
            },
            "layout" => match value.as_str() {
                Some(layout) if signal_output::layouts::layout_channels(layout).is_some() => {
                    entry.layout = Some(layout.to_owned());
                }
                _ => return Err("layout is mono, stereo, quad, 5.1 or 7.1".to_owned()),
            },
            "adapter" => match adapter_of(&value) {
                Ok(_) => entry.adapter = Some(AdapterValue(value)),
                Err(why) => return Err(format!("adapter: {why}")),
            },
            "prefer" => match value.as_str() {
                Some(prefer @ ("author" | "adapter")) => entry.prefer = Some(prefer.to_owned()),
                _ => return Err("prefer is \"author\" or \"adapter\"".to_owned()),
            },
            // ADR 0057: a dmx role's Art-Net node, an osc role's address, a
            // midi role's sources.
            "artnet" => match value.as_str() {
                Some(text) => match signal_output::parse_artnet(text) {
                    Ok(_) => entry.artnet = Some(text.to_owned()),
                    Err(why) => return Err(format!("artnet: {why}")),
                },
                None => return Err("artnet is \"IP[:PORT][/UNIVERSE]\"".to_owned()),
            },
            "osc" => match value.as_str().map(str::parse::<std::net::SocketAddr>) {
                Some(Ok(_)) => entry.osc = value.as_str().map(str::to_owned),
                _ => return Err("osc is \"IP:PORT\"".to_owned()),
            },
            "midi" => match value.as_str() {
                Some(name) if !name.is_empty() => entry.midi = Some(name.to_owned()),
                _ => return Err("midi is a source's name, or \"*\"".to_owned()),
            },
            other => {
                return Err(format!(
                    "unknown key '{other}' (this version reads {})",
                    PLAY_KEYS.join(", ")
                ));
            }
        }
    }
    let external = entry.artnet.is_some() || entry.osc.is_some() || entry.midi.is_some();
    if entry.channels.is_empty() && !external {
        return Err("channels is missing".to_owned());
    }
    Ok(entry)
}

/// The GPU adapters GPU-backed modules may use (`gpu_devices`), as the Setup
/// writes them. `signal_gpu::Selection` is built from it where a GPU device
/// is opened, so that reading the Setup links no GPU library.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GpuDevices {
    /// Every adapter (`gpu_devices = "all"`, the default).
    #[default]
    All,
    /// These, each an adapter's id or its index in the inventory
    /// (`gpu_devices = ["…", …]`); an empty list opens none.
    Only(Vec<String>),
}

impl GpuDevices {
    /// As the Setup writes it: `"all"` or `["…", …]`.
    pub fn describe(&self) -> String {
        match self {
            GpuDevices::All => "\"all\"".to_owned(),
            GpuDevices::Only(entries) => {
                let quoted: Vec<String> = entries.iter().map(|e| format!("\"{e}\"")).collect();
                format!("[{}]", quoted.join(", "))
            }
        }
    }
}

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

/// The Setup file as it was read, so that a save loses nothing it held
/// (review 2026-11-01): a file that did not read wholly (not TOML, another
/// version, a value replaced by its default) is kept beside it, as
/// `setup.toml.bad-<n>`, before the first save replaces it, and the save
/// says where; top-level keys this build does not know are written back
/// by every save; a file that exists but could not be read is never
/// replaced. Signal.app's host and window state save the Setup through it.
#[derive(Debug, Default)]
pub struct SetupFile {
    path: PathBuf,
    /// The file's bytes, to keep before the first save, when it did not
    /// read wholly.
    original: Option<Vec<u8>>,
    /// The file exists and could not be read (why): never replaced.
    unread: Option<String>,
    /// The top-level keys this build does not know, as written.
    unknown: toml::Table,
    /// The file as last read or saved, in the Setup's own form: a save
    /// merges what changed on disk since (another Signal, a hand edit)
    /// with what changed here.
    base: Option<toml::Table>,
}

impl SetupFile {
    /// Reads the Setup at `path` as [`Setup::load`] does, with what its
    /// saves must keep.
    pub fn load(path: &Path) -> (Setup, Vec<String>, SetupFile) {
        let mut file = SetupFile {
            path: path.to_owned(),
            ..SetupFile::default()
        };
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                file.base = Some(normal_form(&Setup::default(), &toml::Table::new()));
                return (Setup::default(), Vec::new(), file);
            }
            Err(error) => {
                let problem = format!("{}: {error}; using the default Setup", path.display());
                file.unread = Some(error.to_string());
                return (Setup::default(), vec![problem], file);
            }
        };
        let text = String::from_utf8_lossy(&bytes);
        let (setup, problems, unknown) = Setup::read_text(&text, path);
        // An unknown key is kept (its problem ends with KEPT): any other
        // problem dropped something the file held.
        if problems.iter().any(|p| !p.ends_with(KEPT)) || matches!(text, std::borrow::Cow::Owned(_))
        {
            file.original = Some(bytes);
        }
        file.base = Some(normal_form(&setup, &unknown));
        file.unknown = unknown;
        (setup, problems, file)
    }

    /// The Setup file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes `setup` atomically, with the unknown keys read. A setting
    /// changed in the file since it was read or saved here, and not here,
    /// is kept: the file's version replaces `setup`'s, so a save never
    /// undoes another Signal's or a hand edit (a setting changed in both
    /// takes `setup`'s). Before the first save of a file that did not read
    /// wholly, its bytes are kept as `<file>.bad-<n>` beside it, and so are
    /// those of an edit since that does not read: `Ok` lists the copies made
    /// (nothing is written when one fails). A file that could not be read is refused, never replaced.
    pub fn save(&mut self, setup: &mut Setup) -> Result<Vec<PathBuf>, String> {
        let path = self.path.clone();
        let not_saved =
            |why: String| format!("the Setup was not saved to {}: {why}", path.display());
        if let Some(why) = &self.unread {
            return Err(not_saved(format!(
                "it could not be read ({why}), so it is not replaced"
            )));
        }
        let mut kept = Vec::new();
        if let Some(bytes) = &self.original {
            kept.push(keep_copy(&self.path, bytes).map_err(|error| {
                not_saved(format!(
                    "its unread original could not be kept beside it ({error})"
                ))
            })?);
        }
        let original = self.original.take();
        let dir = path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(dir).map_err(|error| not_saved(error.to_string()))?;
        // Two Signals saving at once: the second merges the first's file.
        let _lock = signal_project::transaction::ProjectLock::acquire(dir)
            .map_err(|error| not_saved(error.to_string()))?;
        // A hand edit since that does not read (a typo, half a save) is kept
        // beside the file, as one found at the start is (which it may still
        // be: kept once).
        if let Some(bytes) = self.merge_disk(setup)
            && original.as_ref() != Some(&bytes)
        {
            kept.push(keep_copy(&self.path, &bytes).map_err(|error| {
                not_saved(format!("its edit could not be kept beside it ({error})"))
            })?);
        }
        let text = with_unknown(setup.to_toml(), &self.unknown);
        signal_project::transaction::write_atomic(&path, text.as_bytes())
            .map_err(|error| not_saved(error.to_string()))?;
        self.base = Some(normal_form(setup, &self.unknown));
        Ok(kept)
    }

    /// Takes into `setup` (and the unknown keys) what the file changed
    /// since [`base`](SetupFile::base) and `setup` did not. Returns the
    /// file's bytes when they do not read wholly: nothing of them is taken.
    fn merge_disk(&mut self, setup: &mut Setup) -> Option<Vec<u8>> {
        let base = self.base.as_ref()?;
        let bytes = fs::read(&self.path).ok()?;
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return Some(bytes);
        };
        let (on_disk, problems, unknown) = Setup::read_text(text, &self.path);
        if problems.iter().any(|p| !p.ends_with(KEPT)) {
            return Some(bytes);
        }
        let disk = normal_form(&on_disk, &unknown);
        if &disk == base {
            return None;
        }
        let ours = normal_form(setup, &self.unknown);
        let merged = toml::Table::from_iter(merge3(base, &ours, &disk));
        let merged_text = toml::to_string(&merged).ok()?;
        let (next, problems, unknown) = Setup::read_text(&merged_text, &self.path);
        if problems.iter().all(|p| p.ends_with(KEPT)) {
            *setup = next;
            self.unknown = unknown;
        }
        None
    }
}

/// `setup` with `unknown` as one TOML table, the form saves compare.
fn normal_form(setup: &Setup, unknown: &toml::Table) -> toml::Table {
    with_unknown(setup.to_toml(), unknown)
        .parse()
        .unwrap_or_default()
}

/// The three-way merge of tables `ours` and `theirs` from `base`, key by
/// key and into tables both changed: a key only one side changed takes
/// that side's value (absent: removed); one both changed takes `ours`.
fn merge3(
    base: &toml::Table,
    ours: &toml::Table,
    theirs: &toml::Table,
) -> Vec<(String, toml::Value)> {
    let keys: std::collections::BTreeSet<&String> = base
        .keys()
        .chain(ours.keys())
        .chain(theirs.keys())
        .collect();
    let mut merged = Vec::new();
    for key in keys {
        let (b, o, t) = (base.get(key), ours.get(key), theirs.get(key));
        let value = if o == b {
            t
        } else if t == b || o == t {
            o
        } else if let (Some(toml::Value::Table(o)), Some(toml::Value::Table(t))) = (o, t) {
            let empty = toml::Table::new();
            let b = b.and_then(toml::Value::as_table).unwrap_or(&empty);
            merged.push((
                key.clone(),
                toml::Value::Table(toml::Table::from_iter(merge3(b, o, t))),
            ));
            continue;
        } else {
            o
        };
        if let Some(value) = value {
            merged.push((key.clone(), value.clone()));
        }
    }
    merged
}

/// `text` (a Setup's TOML) with the keys of `unknown` it does not hold.
fn with_unknown(text: String, unknown: &toml::Table) -> String {
    if unknown.is_empty() {
        return text;
    }
    let Ok(mut table) = text.parse::<toml::Table>() else {
        return text;
    };
    for (key, value) in unknown {
        table.entry(key.clone()).or_insert_with(|| value.clone());
    }
    toml::to_string(&table).unwrap_or(text)
}

/// Writes `bytes` to the first free `<path>.bad-<n>` (from 1); its path.
fn keep_copy(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let mut name = path.as_os_str().to_owned();
    name.push(".bad-");
    for n in 1..=999u32 {
        let mut candidate = name.clone();
        candidate.push(n.to_string());
        let candidate = PathBuf::from(candidate);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut out) => {
                use std::io::Write;
                let written = out.write_all(bytes).and_then(|()| out.sync_all());
                if let Err(error) = written {
                    let _ = fs::remove_file(&candidate);
                    return Err(error);
                }
                return Ok(candidate);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("999 kept copies exist already"))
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
