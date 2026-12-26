//! The devices, GPU adapters and roles a Setup names, as its file writes
//! them.

use serde::{Deserialize, Serialize};
use signal_audio::DeviceRef;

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
pub(super) fn play_entry(value: toml::Value) -> Result<PlayEntry, String> {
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
