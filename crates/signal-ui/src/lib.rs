//! Signal's UI protocol and local server (ADR 0023, `docs/ui-protocol.md`).
//! It runs on the control thread: the audio thread is reached only through
//! the run's `Controller` and its queues.
//!
//! - [`Host`]: the protocol's state, stepped by its owner's control loop:
//!   the run, the clients, their subscriptions and edits.
//! - The servers: static files over HTTP (a small `std::net` server with a
//!   fixed pool of workers and deadlines: the repository's `ui/` and the
//!   project's `ui/`) and the protocol over a WebSocket
//!   (`tungstenite`), on 127.0.0.1 unless remote clients are allowed
//!   explicitly; every client needs the session token.
//! - [`panel`], [`setup`] and [`player`]: the parameter panel, the Setup
//!   file and how a run opens its devices, shared with Signal.app (M2.5).
//! - [`bindings`]: the binding check of a project's panels (`signal ui
//!   check`, and the protocol's `panel.check` when a panel loads).
//! - [`frames`]: the binary data frames.
//! - [`app`]: Signal.app's rules, shared by its `AppState` and the Host's
//!   app mode ([`Host::new_app`], M2.8-4).
//! - [`document`]: a `.signal` project opened in the app (M2.8-12): its
//!   working folder and whether it is edited.
//! - [`keys`]: the keyboard shortcuts (ADR 0034): the built-in keymap and
//!   the person's `keys.toml` beside the Setup, read, checked and written.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )
)]

pub mod app;
pub mod bindings;
pub mod devices;
pub mod document;
mod entities;
pub mod external;
pub mod frames;
mod host;
mod http;
pub mod keys;
#[cfg(feature = "in-process")]
mod local;
pub mod local_state;
pub mod panel;
pub mod panel_write;
pub mod parts;
pub mod plane;
pub mod plate;
pub mod player;
mod server;
pub mod setup;
pub mod snapshot;
pub mod stacks;
pub mod start_guard;

use std::path::{Path, PathBuf};

pub use host::{
    AppHostConfig, Edits, Finished, FirstRun, Host, HostConfig, ProjectStatus, project_ui,
};
#[cfg(feature = "in-process")]
pub use local::LocalStream;
#[cfg(feature = "in-process")]
pub use server::LocalConnector;
pub use server::{MAX_CLIENTS, PanelTokens, ServerOptions};

/// Whether `file` (a path relative to the project folder `dir`, such as
/// `ui/main.html`) is the project's own: plain names only (no `..`, `.`,
/// root or prefix), and neither the file nor any folder on its way is a
/// link. Only such a presentation file is read or written for a patch: one
/// reached through a link, or leaving the folder, is never read (the host
/// takes it as absent, `signal mcp` refuses the patch), whatever it holds.
pub fn own_file(dir: &Path, file: &str) -> bool {
    let mut at = dir.to_owned();
    let mut named = false;
    for component in Path::new(file).components() {
        let std::path::Component::Normal(name) = component else {
            return false;
        };
        at.push(name);
        named = true;
        if std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return false;
        }
    }
    named
}

/// A presentation file the project owns ([`own_file`]), read: `Ok(None)`
/// when it does not exist, `Err(())` when it is not the project's own and
/// was not read. Checked again after it is opened, so a link swapped in
/// between the check and the open is refused: the opened file must be the
/// one the path names now (same device and inode), the path still free of
/// links, a regular file, and no hard link to another name (`nlink` 1),
/// which could be a file outside the project. What stays possible is a
/// swap and its undoing both within the open, which needs a local process
/// racing the read (accepted risk, ADR 0048).
#[allow(clippy::result_unit_err)]
pub fn read_own_file(dir: &Path, file: &str) -> Result<Option<String>, ()> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    if !own_file(dir, file) {
        return Err(());
    }
    use std::os::unix::fs::OpenOptionsExt;
    let path = dir.join(file);
    // Only a regular file is opened: a FIFO or a device would block the
    // control thread in the open itself. Opened without following a link
    // and without blocking, should one be swapped in after this look.
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    }
    let opening = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path);
    let mut opened = match opening {
        Ok(opened) => opened,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let held = opened.metadata().map_err(|_| ())?;
    let named = std::fs::symlink_metadata(&path).map_err(|_| ())?;
    if !own_file(dir, file)
        || !held.is_file()
        || held.nlink() != 1
        || (held.dev(), held.ino()) != (named.dev(), named.ino())
    {
        return Err(());
    }
    let mut text = String::new();
    opened.read_to_string(&mut text).map_err(|_| ())?;
    Ok(Some(text))
}

/// The protocol version (`hello`, `welcome`, byte 1 of every binary frame).
pub const PROTOCOL: u32 = 1;

/// The page of Signal.app's window, in the UI library (`ui/app/`).
pub const APP_PAGE: &str = "/ui/app/index.html";

/// The schematic's page in `signal ui` (M2.9-1, ADR 0026 §2): the UI
/// library's `schematic.html`.
pub const SCHEMATIC_PAGE: &str = "/schematic";

/// Signal.app's window layout in a project folder (ADR 0032): per screen
/// configuration, its windows and the panel cards each holds. Presentation
/// only, as `ui/schematic.toml` is; written by [`Host::write_windows_then`].
pub const WINDOWS_FILE: &str = "ui/windows.toml";

/// The UI library to serve: the app bundle's own (`Contents/Resources/ui`,
/// beside `Contents/MacOS` and `Contents/Helpers`, where `exe` runs from),
/// else `built`, the repository's `ui/` the program was built from.
pub fn library_dir(exe: Option<&Path>, built: &Path) -> PathBuf {
    let bundled = exe
        .and_then(Path::parent)
        .and_then(Path::parent)
        .map(|contents| contents.join("Resources/ui"));
    match bundled {
        Some(dir) if dir.join("signal-ui.js").is_file() => dir,
        _ => built.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::library_dir;
    use std::fs;
    use std::path::Path;

    #[test]
    fn the_bundle_s_ui_library_is_preferred() {
        let base = std::env::temp_dir().join(format!("signal-ui-library-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let contents = base.join("Signal.app/Contents");
        let exe = contents.join("MacOS/Signal");
        let built = Path::new("/repo/ui");
        assert_eq!(library_dir(Some(&exe), built), built, "no bundled ui/");
        fs::create_dir_all(contents.join("Resources/ui")).unwrap();
        fs::write(contents.join("Resources/ui/signal-ui.js"), "").unwrap();
        assert_eq!(
            library_dir(Some(&exe), built),
            contents.join("Resources/ui")
        );
        let helper = contents.join("Helpers/signal");
        assert_eq!(
            library_dir(Some(&helper), built),
            contents.join("Resources/ui")
        );
        assert_eq!(library_dir(None, built), built);
        fs::remove_dir_all(&base).unwrap();
    }
}
