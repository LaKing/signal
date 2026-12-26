//! A project's `local.toml`: the roles this machine binds for it alone.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use signal_project::device::valid_role;

use super::LOCAL_FILE;
use crate::setup::{DeviceEntry, PlayEntry};

/// `devices.local.toml` of the project folder `dir`, as read: its
/// `[play.<role>]` and `[capture.<role>]` tables and the problems found
/// (never fatal). A missing file is empty.
pub fn read_local(dir: &Path) -> (Local, Vec<String>) {
    let path = dir.join(LOCAL_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (Local::default(), Vec::new());
        }
        Err(error) => return (Local::default(), vec![format!("{LOCAL_FILE}: {error}")]),
    };
    parse_local(&text)
}

/// `devices.local.toml`'s tables (ADR 0038 §6): the Setup's, for this
/// project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Local {
    /// `[play.<role>]`.
    pub play: BTreeMap<String, LocalPlay>,
    /// `[capture.<role>]` (ADR 0038 §7): its device an input.
    pub capture: BTreeMap<String, LocalPlay>,
}

/// One role's override in `devices.local.toml`: any key may be absent
/// (merged over the Setup's key by key).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalPlay {
    /// Its device channels, from 1.
    pub channels: Option<Vec<u16>>,
    /// Its device.
    pub device: Option<DeviceEntry>,
    /// Its layout (ADR 0038 §4).
    pub layout: Option<String>,
    /// Its adapter (ADR 0038 §5.6).
    pub adapter: Option<crate::setup::AdapterValue>,
    /// `prefer` (ADR 0038 §5.4).
    pub prefer: Option<String>,
}

/// [`read_local`] of the text.
pub fn parse_local(text: &str) -> (Local, Vec<String>) {
    let mut found = Local::default();
    let mut problems = Vec::new();
    let table = match text.parse::<toml::Table>() {
        Ok(table) => table,
        Err(error) => {
            problems.push(format!(
                "{LOCAL_FILE}: not valid TOML ({})",
                error.to_string().trim()
            ));
            return (found, problems);
        }
    };
    found.play = parse_section(&table, "play", &mut problems);
    found.capture = parse_section(&table, "capture", &mut problems);
    (found, problems)
}

/// One section's `[<section>.<role>]` tables.
fn parse_section(
    table: &toml::Table,
    section: &str,
    problems: &mut Vec<String>,
) -> BTreeMap<String, LocalPlay> {
    let mut found = BTreeMap::new();
    let Some(tables) = table.get(section) else {
        return found;
    };
    let Some(tables) = tables.as_table() else {
        problems.push(format!(
            "{LOCAL_FILE}: {section} must be tables [{section}.<role>]"
        ));
        return found;
    };
    for (role, entry) in tables {
        let Some(entry) = entry.as_table().filter(|_| valid_role(role)) else {
            problems.push(format!(
                "{LOCAL_FILE}: {section}.{role} is not a role's table; ignored"
            ));
            continue;
        };
        let mut local = LocalPlay::default();
        for (key, value) in entry {
            match key.as_str() {
                "channels" => match value.clone().try_into::<Vec<u16>>() {
                    Ok(channels) if !channels.is_empty() && !channels.contains(&0) => {
                        local.channels = Some(channels);
                    }
                    _ => problems.push(format!(
                        "{LOCAL_FILE}: {section}.{role}.channels: device channels from 1; ignored"
                    )),
                },
                "device" => match value.clone().try_into::<DeviceEntry>() {
                    Ok(device) if !device.name.is_empty() => local.device = Some(device),
                    _ => problems.push(format!(
                        "{LOCAL_FILE}: {section}.{role}.device: a device table (name, id, signature); ignored"
                    )),
                },
                "layout" => match value.as_str() {
                    Some(layout) if signal_output::layouts::layout_channels(layout).is_some() => {
                        local.layout = Some(layout.to_owned());
                    }
                    _ => problems.push(format!(
                        "{LOCAL_FILE}: {section}.{role}.layout: mono, stereo, quad, 5.1 or 7.1; ignored"
                    )),
                },
                "adapter" => match crate::setup::adapter_of(value) {
                    Ok(_) => local.adapter = Some(crate::setup::AdapterValue(value.clone())),
                    Err(why) => problems.push(format!(
                        "{LOCAL_FILE}: {section}.{role}.adapter: {why}; ignored"
                    )),
                },
                "prefer" => match value.as_str() {
                    Some(prefer @ ("author" | "adapter")) => local.prefer = Some(prefer.to_owned()),
                    _ => problems.push(format!(
                        "{LOCAL_FILE}: {section}.{role}.prefer: \"author\" or \"adapter\"; ignored"
                    )),
                },
                other => problems.push(format!(
                    "{LOCAL_FILE}: {section}.{role}: unknown key '{other}'; ignored"
                )),
            }
        }
        found.insert(role.clone(), local);
    }
    found
}

/// `over` merged over `base` key by key.
pub(super) fn merged_entry(over: &LocalPlay, base: Option<&PlayEntry>) -> PlayEntry {
    PlayEntry {
        channels: over
            .channels
            .clone()
            .or_else(|| base.map(|b| b.channels.clone()))
            .unwrap_or_default(),
        device: over
            .device
            .clone()
            .or_else(|| base.and_then(|b| b.device.clone())),
        layout: over
            .layout
            .clone()
            .or_else(|| base.and_then(|b| b.layout.clone())),
        adapter: over
            .adapter
            .clone()
            .or_else(|| base.and_then(|b| b.adapter.clone())),
        prefer: over
            .prefer
            .clone()
            .or_else(|| base.and_then(|b| b.prefer.clone())),
        // ADR 0057: external bindings are the Setup's (machine-wide).
        artnet: base.and_then(|b| b.artnet.clone()),
        osc: base.and_then(|b| b.osc.clone()),
        midi: base.and_then(|b| b.midi.clone()),
    }
}
