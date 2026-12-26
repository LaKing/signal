//! A role bound or unbound, in the Setup or in the project's `local.toml`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use signal_output::MAIN;
use signal_project::device::valid_role;

use super::{GITIGNORE_LINE, LOCAL_FILE};
use crate::setup::{DeviceEntry, PlayEntry, Setup};

/// Where a binding is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The Setup: every project on this machine.
    Machine,
    /// `devices.local.toml`: this project on this machine.
    Project,
}

/// A refused route: an error code of `docs/ui-protocol.md` and the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    /// The code (`bad-message`, `bad-value`, `write-failed`).
    pub code: &'static str,
    /// Why.
    pub message: String,
}

pub(super) fn refused(code: &'static str, message: impl Into<String>) -> Refused {
    Refused {
        code,
        message: message.into(),
    }
}

/// What a route or an unroute did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Routed {
    /// The role.
    pub role: String,
    /// Where it was written.
    pub scope: Scope,
    /// The Setup changed (the caller saves it and plays again).
    pub setup_changed: bool,
    /// `devices.local.toml` was written (the caller plays again).
    pub local_written: bool,
    /// What to tell (a `.gitignore` line written).
    pub notes: Vec<String>,
}

fn scope_of(message: &Value) -> Result<Scope, Refused> {
    match message.get("scope").and_then(Value::as_str) {
        None | Some("machine") => Ok(Scope::Machine),
        Some("project") => Ok(Scope::Project),
        Some(other) => Err(refused(
            "bad-value",
            format!("scope is \"machine\" or \"project\", not \"{other}\""),
        )),
    }
}

fn role_of(message: &Value) -> Result<String, Refused> {
    let role = message
        .get("role")
        .and_then(Value::as_str)
        .ok_or_else(|| refused("bad-message", "a route needs `role`"))?;
    if !valid_role(role) {
        return Err(refused(
            "bad-value",
            format!("`{role}` is not a role: [a-z][a-z0-9_]*"),
        ));
    }
    Ok(role.to_owned())
}

fn channels_of(message: &Value) -> Result<Vec<u16>, Refused> {
    let list = message
        .get("channels")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            refused(
                "bad-message",
                "a route needs `channels`, a list of device channels from 1",
            )
        })?;
    let channels = list
        .iter()
        .map(|c| {
            c.as_u64()
                .and_then(|c| u16::try_from(c).ok())
                .filter(|&c| c > 0)
                .ok_or_else(|| {
                    refused(
                        "bad-value",
                        format!("'{c}' is not a device channel (1, 2, …)"),
                    )
                })
        })
        .collect::<Result<Vec<u16>, Refused>>()?;
    if channels.is_empty() {
        return Err(refused("bad-value", "channels is empty"));
    }
    if (0..channels.len()).any(|i| {
        channels
            .iter()
            .skip(i + 1)
            .any(|c| channels.get(i) == Some(c))
    }) {
        return Err(refused("bad-value", "a device channel is listed twice"));
    }
    Ok(channels)
}

fn device_of(message: &Value) -> Result<Option<DeviceEntry>, Refused> {
    match message.get("device") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => serde_json::from_value::<DeviceEntry>(value.clone())
            .ok()
            .filter(|d| !d.name.is_empty())
            .map(Some)
            .ok_or_else(|| refused("bad-value", "device is {name, id, signature} or null")),
    }
}

/// `device.route` (ADR 0038 §10, `docs/ui-protocol.md`): binds `role` to
/// `channels` (from 1, in the play side's port order) of `device` (absent
/// or null: the clock device), for every project (`scope: "machine"`, the
/// default: the Setup, changed in memory) or this one (`"project"`:
/// `devices.local.toml` in `dir`, written now). `main` on the machine
/// scope writes its short form, `output_channels`; with a device other
/// than the clock device, that device becomes the Setup's output (the
/// clock).
pub fn route(message: &Value, setup: &mut Setup, dir: Option<&Path>) -> Result<Routed, Refused> {
    let role = role_of(message)?;
    let channels = channels_of(message)?;
    let device = device_of(message)?;
    let scope = scope_of(message)?;
    let mut notes = Vec::new();
    // ADR 0038 §4, §7: a capture role's input channels, the Setup's
    // `[capture.<role>]` (its device: the Setup's input without one).
    match message.get("side").and_then(Value::as_str) {
        None | Some("play") => {}
        Some("capture") => {
            if scope == Scope::Project {
                let dir =
                    dir.ok_or_else(|| refused("no-project", "open a project folder first"))?;
                write_local(
                    dir,
                    "capture",
                    &role,
                    Some((&channels, device.as_ref())),
                    &mut notes,
                )?;
                return Ok(Routed {
                    role,
                    scope,
                    setup_changed: false,
                    local_written: true,
                    notes,
                });
            }
            let entry = PlayEntry::rebound(setup.capture.get(&role), channels, device);
            setup.capture.insert(role.clone(), entry);
            return Ok(Routed {
                role,
                scope,
                setup_changed: true,
                local_written: false,
                notes,
            });
        }
        Some(other) => {
            return Err(refused(
                "bad-value",
                format!("side is \"play\" or \"capture\", not \"{other}\""),
            ));
        }
    }
    match scope {
        Scope::Machine => {
            if role == MAIN {
                if let Some(device) = device
                    && setup
                        .output
                        .as_ref()
                        .is_none_or(|o| !same_device(o, &device))
                {
                    setup.output = Some(device);
                }
                // `[play.main]`'s layout, adapter and `prefer` stay; only
                // a binding with nothing but channels takes the short form.
                let entry = PlayEntry::rebound(setup.play.get(MAIN), channels.clone(), None);
                if entry
                    == (PlayEntry {
                        channels: channels.clone(),
                        ..PlayEntry::default()
                    })
                {
                    setup.output_channels = Some(channels);
                    setup.play.remove(MAIN);
                } else {
                    setup.output_channels = None;
                    setup.play.insert(MAIN.to_owned(), entry);
                }
            } else {
                // A device equal to the clock device is written as none,
                // so the binding follows the clock.
                let device =
                    device.filter(|d| setup.output.as_ref().is_none_or(|o| !same_device(o, d)));
                let entry = PlayEntry::rebound(setup.play.get(&role), channels, device);
                setup.play.insert(role.clone(), entry);
            }
            Ok(Routed {
                role,
                scope,
                setup_changed: true,
                local_written: false,
                notes,
            })
        }
        Scope::Project => {
            let dir = dir.ok_or_else(|| refused("no-project", "open a project folder first"))?;
            write_local(
                dir,
                "play",
                &role,
                Some((&channels, device.as_ref())),
                &mut notes,
            )?;
            Ok(Routed {
                role,
                scope,
                setup_changed: false,
                local_written: true,
                notes,
            })
        }
    }
}

/// `device.unroute`: removes `role`'s binding from the Setup (`main`: its
/// `output_channels`, so it plays on channels 1 to its width) or from
/// `devices.local.toml`.
pub fn unroute(message: &Value, setup: &mut Setup, dir: Option<&Path>) -> Result<Routed, Refused> {
    let role = role_of(message)?;
    let scope = scope_of(message)?;
    let mut notes = Vec::new();
    let capture = match message.get("side").and_then(Value::as_str) {
        None | Some("play") => false,
        Some("capture") => true,
        Some(other) => {
            return Err(refused(
                "bad-value",
                format!("side is \"play\" or \"capture\", not \"{other}\""),
            ));
        }
    };
    let section = if capture { "capture" } else { "play" };
    match scope {
        Scope::Machine if capture => {
            let removed = setup.capture.remove(&role).is_some();
            Ok(Routed {
                role,
                scope,
                setup_changed: removed,
                local_written: false,
                notes,
            })
        }
        Scope::Machine => {
            let removed = setup.play.remove(&role).is_some();
            let short = role == MAIN && setup.output_channels.take().is_some();
            Ok(Routed {
                role,
                scope,
                setup_changed: removed || short,
                local_written: false,
                notes,
            })
        }
        Scope::Project => {
            let dir = dir.ok_or_else(|| refused("no-project", "open a project folder first"))?;
            write_local(dir, section, &role, None, &mut notes)?;
            Ok(Routed {
                role,
                scope,
                setup_changed: false,
                local_written: true,
                notes,
            })
        }
    }
}

fn same_device(a: &DeviceEntry, b: &DeviceEntry) -> bool {
    match (&a.id, &b.id) {
        (Some(x), Some(y)) => x == y,
        _ => a.name == b.name && a.signature == b.signature,
    }
}

/// Writes (or, with `None`, removes) `role`'s table of `section` (`play`
/// or `capture`) in `dir`'s `devices.local.toml`, keeping everything else
/// (comments, other roles, the plane's places); atomic. The first write
/// inside a git work tree appends the file to the project folder's
/// `.gitignore`.
pub(super) fn write_local(
    dir: &Path,
    section: &str,
    role: &str,
    binding: Option<(&[u16], Option<&DeviceEntry>)>,
    notes: &mut Vec<String>,
) -> Result<(), Refused> {
    let path = dir.join(LOCAL_FILE);
    let failed = |e: String| refused("write-failed", format!("{LOCAL_FILE}: {e}"));
    let before = match fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(failed(error.to_string())),
    };
    if before.is_none() && binding.is_none() {
        return Ok(());
    }
    let mut doc = before
        .as_deref()
        .unwrap_or("")
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| failed(format!("not valid TOML ({})", e.to_string().trim())))?;
    let play = doc
        .entry(section)
        .or_insert_with(|| {
            let mut table = toml_edit::Table::new();
            table.set_implicit(true);
            toml_edit::Item::Table(table)
        })
        .as_table_mut()
        .ok_or_else(|| failed(format!("{section} is not a table")))?;
    match binding {
        None => {
            play.remove(role);
        }
        Some((channels, device)) => {
            // Only the channels and the device change: the role's layout
            // (while it has as many channels), adapter, `prefer` and
            // comments stay.
            if !play.get(role).is_some_and(toml_edit::Item::is_table_like) {
                play.insert(role, toml_edit::Item::Table(toml_edit::Table::new()));
            }
            let table = play
                .get_mut(role)
                .and_then(toml_edit::Item::as_table_like_mut)
                .ok_or_else(|| failed(format!("{section}.{role} is not a table")))?;
            let mut list = toml_edit::Array::new();
            for &c in channels {
                list.push(i64::from(c));
            }
            table.insert("channels", toml_edit::value(list));
            match device {
                Some(device) => {
                    let mut inline = toml_edit::InlineTable::new();
                    inline.insert("name", device.name.as_str().into());
                    if let Some(id) = &device.id {
                        inline.insert("id", id.as_str().into());
                    }
                    inline.insert("signature", device.signature.as_str().into());
                    table.insert("device", toml_edit::value(inline));
                }
                None => {
                    table.remove("device");
                }
            }
            let fits = |layout: &str| {
                signal_output::layouts::layout_channels(layout)
                    .is_some_and(|c| c.len() == channels.len())
            };
            if table
                .get("layout")
                .and_then(toml_edit::Item::as_str)
                .is_some_and(|l| !fits(l))
            {
                table.remove("layout");
            }
        }
    }
    let text = doc.to_string();
    signal_project::transaction::write_atomic(&path, text.as_bytes())
        .map_err(|e| failed(e.to_string()))?;
    if before.is_none()
        && let Some(note) = ignore_in_git(dir).map_err(failed)?
    {
        notes.push(note);
    }
    Ok(())
}

/// ADR 0038 §6: inside a git work tree (a `.git` found upward from `dir`),
/// appends `devices.local.toml` to `dir`'s `.gitignore` unless that exact
/// line is there; the note to show when it did.
fn ignore_in_git(dir: &Path) -> Result<Option<String>, String> {
    // A `.signal` project's state folder (`crate::local_state`) is no
    // project folder: only a folder holding `project.toml` gains the line.
    if !dir.join(signal_project::PROJECT_FILE).is_file() || !inside_git(dir) {
        return Ok(None);
    }
    let path = dir.join(".gitignore");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!(".gitignore: {error}")),
    };
    if text.lines().any(|l| l.trim_end() == GITIGNORE_LINE) {
        return Ok(None);
    }
    let mut next = text;
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(GITIGNORE_LINE);
    next.push('\n');
    signal_project::transaction::write_atomic(&path, next.as_bytes())
        .map_err(|e| format!(".gitignore: {e}"))?;
    Ok(Some(format!(
        "{LOCAL_FILE} holds this machine's routing; it was added to the project folder's .gitignore"
    )))
}

fn inside_git(dir: &Path) -> bool {
    let mut at: Option<PathBuf> = fs::canonicalize(dir).ok();
    while let Some(here) = at {
        if here.join(".git").exists() {
            return true;
        }
        at = here.parent().map(Path::to_path_buf);
    }
    false
}
