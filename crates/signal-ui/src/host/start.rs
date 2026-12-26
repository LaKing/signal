//! A host started: its server, its Setup and its first run.

use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use signal_engine::{Provenance, RtOptions};

use super::Host;
use super::app_mode::AppMode;
use super::audition::Auditions;
use super::clients::Clients;
use super::config::{AppHostConfig, FirstRun, HostConfig};
use super::live::LiveState;
use super::opening::Opening;
use super::queue::LockQueue;
use super::subs::Subscriptions;
use crate::app;
use crate::keys::{self, Keys};
use crate::panel::Panel;
use crate::player::Backend;
use crate::server::Server;
use crate::setup::{DEFAULT_BUFFER, SetupFile};
use crate::start_guard::StartGuard;

impl Host {
    /// Starts the servers and plays the project with `config.first`.
    pub fn new(config: HostConfig) -> Result<Host, String> {
        let server = Server::start(&config.server)
            .map_err(|error| format!("the UI server did not start: {error}"))?;
        Host::with_server(config, server)
    }

    /// In process (`in-process`: `signal mcp` and the tests): a host whose servers bind nothing; clients connect with
    /// [`connect_local`](Host::connect_local) and are served by the same
    /// WebSocket connection code as over TCP.
    #[cfg(feature = "in-process")]
    pub fn new_local(config: HostConfig) -> Result<Host, String> {
        let server = Server::start_local(&config.server)
            .map_err(|error| format!("the UI server did not start: {error}"))?;
        Host::with_server(config, server)
    }

    /// In process (`in-process`): a new client's end of an in-process connection (a
    /// [`new_local`](Host::new_local) host's only way in).
    #[cfg(feature = "in-process")]
    pub fn connect_local(&self) -> crate::LocalStream {
        self.server.connect_local()
    }

    /// In process (`in-process`): a new HTTP client's end of an in-process connection,
    /// served by the HTTP workers (its requests carry `Host: 127.0.0.1:0`).
    #[cfg(feature = "in-process")]
    pub fn connect_local_http(&self) -> crate::LocalStream {
        self.server.local_connector().connect_http()
    }

    /// Signal.app's server (app mode): starts the servers, opens the project
    /// (else the Setup's last one) without playing it.
    pub fn new_app(config: AppHostConfig) -> Result<Host, String> {
        let server = Server::start(&config.server)
            .map_err(|error| format!("the UI server did not start: {error}"))?;
        Ok(Host::with_app(config, server))
    }

    /// In process (`in-process`): [`new_app`](Host::new_app) with servers that bind
    /// nothing (clients connect in process).
    #[cfg(feature = "in-process")]
    pub fn new_app_local(config: AppHostConfig) -> Result<Host, String> {
        let server = Server::start_local(&config.server)
            .map_err(|error| format!("the UI server did not start: {error}"))?;
        Ok(Host::with_app(config, server))
    }

    fn with_app(config: AppHostConfig, server: Server) -> Host {
        let AppHostConfig {
            setup_path,
            project,
            open_root,
            registry,
            backend,
            compute,
            server: options,
            plays,
        } = config;
        // App mode plays every run from the Setup (`app::start`): the
        // first run's options and `rt` are not used.
        let config = HostConfig {
            dir: PathBuf::new(),
            source: PathBuf::new(),
            temporary: None,
            registry,
            setup_path,
            backend,
            first: FirstRun {
                device: None,
                buffer: DEFAULT_BUFFER,
                threads: 0,
            },
            rt: RtOptions::default(),
            boundary_data: false,
            recording: false,
            provenance: Provenance::default(),
            compute,
            server: options,
            ceiling: None,
        };
        let mode = AppMode {
            plays,
            ..AppMode::default()
        };
        let mut host = Host::blank(config, server, Some(mode));
        host.opening.open_root = open_root;
        let asked = project.is_some();
        if let Some(path) = app::initial_project(project, &host.setup) {
            // One asked for is opened whatever the last start did.
            let guarded = if asked {
                Ok(None)
            } else {
                StartGuard::enter(&host.setup_path, &path).map(Some)
            };
            let opened = guarded.and_then(|guard| {
                if let Some(mode) = host.app.as_mut() {
                    mode.starting = guard;
                }
                host.open_path(&path)
            });
            // A refused .signal opens nothing; the window says why.
            if let Err(message) = opened {
                if let Some(mode) = host.app.as_mut() {
                    mode.message = Some(message);
                }
            } else {
                // Saved with the next change to the Setup.
                app::opened(&mut host.setup, path);
                host.autoplay();
            }
        }
        host.sync_scope();
        host
    }

    fn with_server(config: HostConfig, server: Server) -> Result<Host, String> {
        let mut host = Host::blank(config, server, None);
        let (run, notes) = host.build(true)?;
        host.messages.extend(notes);
        host.install(run);
        host.sync_scope();
        Ok(host)
    }

    fn blank(config: HostConfig, server: Server, app: Option<AppMode>) -> Host {
        let (setup, setup_problems, setup_file) = SetupFile::load(&config.setup_path);
        let keys_file = keys::keys_path(&config.setup_path);
        let keys_stamp = keys::stamp(&keys_file);
        let keys = Keys::load(&keys_file);
        let mut host = Host {
            registry: config.registry,
            setup_path: config.setup_path,
            setup,
            setup_problems,
            setup_file,
            backend: config.backend,
            devices: Vec::new(),
            devices_error: None,
            devices_seen: None,
            devices_looked: Instant::now(),
            compute: config.compute,
            first: config.first,
            rt: config.rt,
            boundary_data: config.boundary_data,
            recording: config.recording,
            provenance: config.provenance,
            ceiling: config.ceiling,
            server,
            run: None,
            panel: Panel::default(),
            plan: None,
            rate: 0,
            clients: Clients::default(),
            subs: Subscriptions::default(),
            live: LiveState::default(),
            reports: Vec::new(),
            muted: Vec::new(),
            sleeps: Vec::new(),
            meters: Vec::new(),
            inputs: Vec::new(),
            blocks: Vec::new(),
            snapshots: Vec::new(),
            writes: 0,
            messages: Vec::new(),
            app,
            opening: Opening {
                dir: config.dir,
                // Unique across runs of the app (a page reconnecting to a new
                // run never matches an old opening); no semantics depend on it.
                generation: SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(1, |d| u64::try_from(d.as_millis()).unwrap_or(1)),
                source: config.source,
                temporary: config.temporary,
                open_root: PathBuf::new(),
                document: None,
                local_id: None,
                restorable: std::collections::HashSet::new(),
            },
            saves: Vec::new(),
            folder_save: None,
            auditions: Auditions::default(),
            unsaved_pushed: None,
            graph_pushed: None,
            graph_stopped: None,
            graph_playing: None,
            counts: (0, 0, 0),
            reloads: 0,
            #[cfg(feature = "test-hooks")]
            before_lock: None,
            idle_watch: None,
            keys,
            keys_stamp,
            keys_polled: Instant::now(),
            keys_version: 0,
            queue: LockQueue::default(),
            unloaded: None,
        };
        for problem in host.keys.report() {
            host.messages.push(format!("keys: {problem}"));
        }
        // `signal ui` of a `.signal` file: its machine-local state.
        host.identify();
        // The watch's first look goes with the list, so a change before
        // the next look is one (the review of 3f07c04).
        if matches!(host.backend, Backend::CoreAudio) {
            host.devices_seen = signal_audio::devices_seen();
        }
        host.list_devices();
        host
    }
}
