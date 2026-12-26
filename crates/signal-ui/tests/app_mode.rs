//! M2.8-4: the host in app mode (Signal.app's server): it starts stopped,
//! plays and stops on `transport.*` with the Setup, pushes the status line,
//! opens another project (and serves its panels), keeps a device chosen by
//! identity, takes the wake policy, and commits while stopped. `signal ui`
//! (CLI mode) refuses the app's messages. M2.8-12: .signal project files
//! (open, edited, Save, Save As, Revert to Saved, close) and `signal ui`'s
//! reopen.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{Rig, Transport, copy_dir, devices, root};
use serde_json::{Value, json};
use signal_audio::DeviceInfo;
use signal_core::Registry;
use signal_project::archive;
use signal_ui::player::Backend;
use signal_ui::{AppHostConfig, Edits, Host, ServerOptions};

#[path = "app_mode/devices.rs"]
mod devices;
#[path = "app_mode/documents.rs"]
mod documents;
#[path = "app_mode/graphs.rs"]
mod graphs;
#[path = "app_mode/reverts.rs"]
mod reverts;
#[path = "app_mode/saves.rs"]
mod saves;
#[path = "app_mode/transport.rs"]
mod transport;
#[path = "app_mode/waiting.rs"]
mod waiting;

/// A host in app mode on the null driver, its folder holding the tone
/// project (or a copy of `project`).
fn app_rig(name: &str, transport: Transport, project: Option<&Path>) -> Rig {
    app_rig_with(name, transport, project, false)
}

/// [`app_rig`], playing whenever switched on (`plays`, Signal.app's: ADR
/// 0033) or starting stopped.
fn app_rig_with(name: &str, transport: Transport, project: Option<&Path>, plays: bool) -> Rig {
    app_rig_listing(name, transport, project, plays, devices())
}

/// [`app_rig_with`] on the null backend listing `listed`.
fn app_rig_listing(
    name: &str,
    transport: Transport,
    project: Option<&Path>,
    plays: bool,
    listed: Vec<DeviceInfo>,
) -> Rig {
    let base = std::env::temp_dir().join(format!(
        "signal-ui-app-{name}-{transport:?}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    let dir = base.join("project");
    match project {
        Some(project) => copy_dir(project, &dir),
        None => {
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("project.toml"), common::TONE).unwrap();
        }
    }
    let setup = base.join("setup.toml");
    let mut registry = Registry::new();
    signal_std::register(&mut registry).unwrap();
    let config = AppHostConfig {
        setup_path: setup.clone(),
        project: Some(dir.clone()),
        open_root: base.join("Open"),
        registry,
        backend: Backend::Null(listed),
        compute: vec!["CPU: test".to_owned()],
        server: ServerOptions {
            port: 0,
            remote: false,
            ui_dir: root().join("ui"),
            project_ui: PathBuf::new(),
            client_queue: 256,
        },
        plays,
    };
    let host = match transport {
        Transport::Tcp => Host::new_app(config),
        Transport::Local => Host::new_app_local(config),
    }
    .unwrap();
    Rig {
        host: Some(host),
        dir,
        setup,
    }
}

/// Review 2026-11-01 (setup-overwritten-after-bad-load): a Setup that did
/// not read (not TOML, a newer version) is kept beside it before Signal.app
/// saves over it, open to close, and the host says where; a key it does not
/// know survives the save. Scratch Setup paths only.
#[test]
fn a_setup_that_did_not_read_is_kept_before_it_is_saved() {
    for (name, text) in [
        ("newer", "version = 999\nbuffer = 64\n"),
        ("malformed", "version = 1\nbuffer = [\n"),
        (
            "unknown",
            "version = 1\nbuffer = 64\nfuture_key = \"kept\"\n",
        ),
    ] {
        let base = std::env::temp_dir().join(format!(
            "signal-ui-app-bad-setup-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let dir = base.join("project");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("project.toml"), common::TONE).unwrap();
        let setup = base.join("setup.toml");
        fs::write(&setup, text).unwrap();
        let mut registry = Registry::new();
        signal_std::register(&mut registry).unwrap();
        let mut host = Host::new_app_local(AppHostConfig {
            setup_path: setup.clone(),
            project: Some(dir.clone()),
            open_root: base.join("Open"),
            registry,
            backend: Backend::Null(devices()),
            compute: Vec::new(),
            server: ServerOptions {
                port: 0,
                remote: false,
                ui_dir: root().join("ui"),
                project_ui: PathBuf::new(),
                client_queue: 16,
            },
            plays: false,
        })
        .unwrap();
        // Another project opened saves the Setup; so does the close.
        host.open_project(&dir, Edits::Ask).unwrap();
        let said = host.close(None, true);
        let kept = base.join("setup.toml.bad-1");
        let saved = fs::read_to_string(&setup).unwrap();
        assert!(saved.contains("version = 1"), "{name}: {saved}");
        if name == "unknown" {
            assert!(!kept.exists(), "{name}: nothing dropped, nothing kept");
            assert!(saved.contains("future_key = \"kept\""), "{saved}");
            assert!(saved.contains("buffer = 64"), "{saved}");
        } else {
            assert_eq!(fs::read_to_string(&kept).unwrap(), text, "{name}");
            assert!(
                !base.join("setup.toml.bad-2").exists(),
                "{name}: kept once, before the first save"
            );
            assert!(
                said.iter().any(|m| m.contains("setup.toml.bad-1")),
                "{name}: {said:?}"
            );
        }
        let _ = fs::remove_dir_all(&base);
    }
}

fn status(rig: &mut Rig, ws: &mut common::Ws, playing: bool) -> Value {
    rig.wait(ws, "status", |got| {
        got.of("status")
            .filter(|s| s["playing"] == playing)
            .cloned()
    })
}

fn a_commit_while_stopped_writes_once(transport: Transport) {
    let mut rig = app_rig("commit", transport, None);
    let (mut ws, _) = rig.client();
    let committed = rig.request(
        &mut ws,
        1,
        json!({"type": "commit", "address": "/out.gain", "value": 0.25}),
        "committed",
    );
    assert_eq!(committed["writes"], 1);
    let text = fs::read_to_string(rig.dir.join("project.toml")).unwrap();
    assert!(text.contains("out = { module = \"std.audio_out\", gain = 0.25 }"));
    let described = rig.request(&mut ws, 2, json!({"type": "describe"}), "describe");
    let gain = described["controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["address"] == "/out.gain")
        .unwrap()
        .clone();
    assert_eq!(gain["base"], 0.25);
    rig.finish();
}

/// auditor-1-7: a composite's inner parameter shows the value a stopped
/// commit wrote for the parameter it exports.
fn a_stopped_commit_updates_the_inner_bases(transport: Transport) {
    let mut rig = app_rig("inner", transport, Some(&root().join("projects/kick")));
    let (mut ws, _) = rig.client();
    let inner = |described: &Value| {
        described["instances"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["address"] == "/drums/kick/amp_env")
            .unwrap()["parameters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "decay_ms")
            .unwrap()["base"]
            .clone()
    };
    let before = rig.request(&mut ws, 1, json!({"type": "describe"}), "describe");
    assert_eq!(inner(&before), 420.0);
    rig.request(
        &mut ws,
        2,
        json!({"type": "commit", "address": "/drums.kick_decay", "value": 500}),
        "committed",
    );
    let after = rig.request(&mut ws, 3, json!({"type": "describe"}), "describe");
    assert_eq!(inner(&after), 500.0);
    rig.finish();
}

/// M2.8-12: `rig`'s folder packed into `<base>/<name>.signal`.
fn packed(rig: &Rig, name: &str) -> PathBuf {
    let file = rig.setup.with_file_name(format!("{name}.signal"));
    archive::write_atomic(&file, &archive::pack(&rig.dir).unwrap()).unwrap();
    file
}

/// The out.gain written in the project.toml of the folder `dir`.
fn gain_in(dir: &Path) -> String {
    let text = fs::read_to_string(dir.join("project.toml")).unwrap();
    text.lines()
        .find(|l| l.starts_with("out ="))
        .unwrap()
        .to_owned()
}

/// The out.gain the `.signal` file `file` holds.
fn gain_of(file: &Path) -> String {
    let dir = file.with_extension("check");
    let _ = fs::remove_dir_all(&dir);
    archive::unpack(&fs::read(file).unwrap(), &dir).unwrap();
    let gain = gain_in(&dir);
    fs::remove_dir_all(&dir).unwrap();
    gain
}

fn commit(rig: &mut Rig, ws: &mut common::Ws, id: u64, value: f64) {
    rig.request(
        ws,
        id,
        json!({"type": "commit", "address": "/out.gain", "value": value}),
        "committed",
    );
}

/// Steps until an `app` push says the project is edited.
fn wait_edited(rig: &mut Rig, ws: &mut common::Ws) {
    rig.wait(ws, "edited", |got| {
        got.of("app")
            .filter(|a| a["project"]["edited"] == true)
            .cloned()
    });
}

both!(
    a_commit_while_stopped_writes_once,
    a_stopped_commit_updates_the_inner_bases,
);
