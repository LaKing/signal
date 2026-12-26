//! `signal-app`: Signal.app's windows (ADR 0013, 0023, 0032), each a tao
//! window with a wry WebView on the app's own UI server ([`AppServer`]):
//! a main window (the app's page), a schematic window or a panel window,
//! any number of each, on any screen. `--setup <file>` and `--project <dir
//! or .signal>` choose the Setup file and the project to open, for tests
//! and scripting.
//!
//! The menu bar is native (`muda`, M2.8-11): the app menu (Settings…,
//! Quit), File (Open…, Save, Save As…, Revert to Saved…, Interface
//! Setup…, Quit), Edit, so
//! the page's text fields get the system's shortcuts, Project, Window (New
//! Main, Schematic and Panel Window, Reset Layout, Minimize, Zoom, full
//! screen and the window list) and Help (Keyboard Shortcuts). Each of
//! Signal's own items takes its chord from the keymap (ADR 0034: the
//! built-in `ui/lib/keys.default.js` and the person's `keys.toml` beside
//! the Setup), set again whenever the control thread says it changed; a
//! command's other chords come from the page (`menu.run`). Settings… and
//! Help ▸ Keyboard Shortcuts open the Settings window, which is no project
//! window (never in the layout; closing it closes only it). Save and Interface Setup are handed to a main window's page,
//! which runs them (a `signal-menu` event; without a main window one is
//! opened for them). Open… and Save As… show the system's panels; a
//! chosen, dropped or Finder-opened folder, `project.toml` or `.signal`
//! file is opened by the server (M2.8-12). While a `.signal` project is
//! edited, closing the last window, Quit and opening another project ask
//! "Save changes to <name>?" (`window::prompt_buttons`); closing any other
//! window just closes it. Revert to Saved…, enabled only while a `.signal`
//! project has changes (`window::can_revert`), asks "Revert to the last
//! saved version of <name>?" (Cancel, Revert) and then opens the file again
//! through the server, its changes let go.
//!
//! The windows' layout (ADR 0032) is the project's `ui/windows.toml`,
//! under the key of the connected screens (`layout::screen_key`): applied
//! at start, when another project opens and when the screens change
//! (looked at every second); without an entry for the key, the default
//! state (one main window on the main screen with every card). Moving,
//! resizing, opening or closing a window, or moving a card, writes the
//! key's entry a second after the last change (through the control
//! thread, which takes the write as seen). A panel card is moved from its
//! context menu: the page tells the app (`card.move`, wry's
//! IPC), which moves it and tells every window what it shows
//! (`signal-window`).

use clap::Parser;
use muda::MenuEvent;
use objc2::MainThreadMarker;
use serde_json::Value;
use signal_app::layout::{Change, Monitor, Screens, Tracker, ViewState, WindowView, screens_of};
use signal_app::restart;
use signal_app::server::{AppConfig, AppServer};
use signal_app::setup::{Setup, setup_path};
use signal_app::state::Backend;
use signal_app::window::{
    MenuAction, QuitRoute, RevertPrompt, default_save_name, menu_chords, origin_of,
};
use signal_ui::ProjectStatus;
use signal_ui::document::open_root;
use signal_ui::keys::{Keys, keys_path};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::WindowId;

#[path = "main/dialogs.rs"]
mod dialogs;
#[path = "main/menu.rs"]
mod menu;
#[path = "main/page.rs"]
mod page;
#[path = "main/projects.rs"]
mod projects;
#[cfg(test)]
#[path = "main/tests.rs"]
mod tests;
#[path = "main/windows.rs"]
mod windows;

use dialogs::{choose_project, choose_save, reset_alert, sheet_answer, stopped_alert};
use menu::menu_bar;
use projects::{
    closing, open_answered, open_included, open_project, reset_layout, revert, revert_answered,
    save_as,
};
use windows::Windows;

/// Signal.app: interface setup, play and stop, meters, panels.
#[derive(Parser, Debug, PartialEq)]
#[command(name = "signal-app")]
struct Args {
    /// The Setup file (else SIGNAL_SETUP, else
    /// ~/Library/Application Support/Signal/setup.toml).
    #[arg(long)]
    setup: Option<PathBuf>,
    /// The project folder or .signal file to open (else the Setup's last
    /// project).
    #[arg(long)]
    project: Option<PathBuf>,
}

/// What the menu bar, the WebViews and the server tell the event loop.
#[derive(Debug)]
enum UserEvent {
    /// One of Signal's own menu items.
    Menu(MenuAction),
    /// What was dropped on a window (a folder or `.signal` file is opened).
    Dropped(PathBuf),
    /// The open project or its edited state changed (the titles).
    Project(Option<ProjectStatus>),
    /// A window's page said something (wry's IPC: `window.ready`,
    /// `card.move`, `window.show`, `window.fit`, `menu.run`).
    Page(WindowId, String),
    /// The keymap changed (ADR 0034): each menu action's chord.
    Keys(Vec<(MenuAction, Option<String>)>),
    /// A file under the UI library changed (`SIGNAL_UI_DEV`): every page reloads.
    UiChanged,
    /// The control thread ended by a panic: what it said.
    Stopped(String),
    /// A system panel closed: what it was for, and the path chosen (None:
    /// cancelled). The panels run modeless ([`begin_panel`]).
    Chosen(Choice, Option<PathBuf>),
    /// An alert closed: what it asked, the button answered (its index, the
    /// first 0; None for another answer) and the project folder it asked
    /// about. The alerts run as sheets ([`begin_alert`]).
    Answered(Asked, Option<usize>, Option<PathBuf>),
}

/// What an alert asked.
#[derive(Debug)]
enum Asked {
    /// "Save changes?" before closing by the route (a window's close
    /// button, Quit).
    Close(QuitRoute),
    /// "Save changes?" before the project at the path (already checked by
    /// `dropped`) opens.
    Open(PathBuf),
    /// "Revert to Saved?".
    Revert,
    /// "Reset the window layout?".
    ResetLayout,
    /// "Signal's engine stopped": Quit, or stay to look.
    Stopped,
    /// "Open which project?": the includes' paths, in button order.
    Include(Vec<PathBuf>),
}

/// What a system panel was opened for.
#[derive(Debug)]
enum Choice {
    /// Open…: a project to open.
    Open,
    /// Save As…: the `.signal` file to save the project as.
    SaveAs,
    /// ADR 0051 §10: a folder for an instrument's export or import, answered
    /// to the page of `window` under the request's `id`.
    Folder {
        window: WindowId,
        id: Value,
        export: bool,
    },
}

type Target = EventLoopWindowTarget<UserEvent>;

/// A write's answer from the control thread.
type Answer = Receiver<Result<(), String>>;

type Proxy = EventLoopProxy<UserEvent>;

/// How often the screens are looked at (tao tells no screen change).
const SCREEN_POLL: Duration = Duration::from_secs(1);

/// New Panel Window's size, in points.
const PANEL_SIZE: (f64, f64) = (600.0, 400.0);

/// New Schematic Window's size, in points.
const SCHEMATIC_SIZE: (f64, f64) = (1200.0, 800.0);

/// The Settings window's size, in points.
const SETTINGS_SIZE: (f64, f64) = (760.0, 640.0);

/// The connected screens as tao lists them.
fn screens(target: &Target) -> Screens {
    let handles: Vec<_> = target.available_monitors().collect();
    let primary = target.primary_monitor();
    let monitors: Vec<Monitor> = handles
        .iter()
        .map(|m| Monitor {
            name: m.name().unwrap_or_else(|| "screen".to_owned()),
            width: m.size().width,
            height: m.size().height,
            scale: m.scale_factor(),
            x: m.position().x,
            y: m.position().y,
        })
        .collect();
    let primary = primary.and_then(|p| handles.iter().position(|m| *m == p));
    screens_of(&monitors, primary)
}

/// The script that dispatches window event `event` with `detail` (JSON).
fn event_script(event: &str, detail: &Value) -> String {
    format!("window.dispatchEvent(new CustomEvent('{event}', {{ detail: {detail} }}))")
}

/// The script that tells a page its window's view state (`signal-view`, ADR 0047 §3, §5).
fn view_script(state: &ViewState) -> String {
    event_script("signal-view", &state.to_json())
}

fn main() -> ExitCode {
    let args = Args::parse();
    let path = match setup_path(
        args.setup.as_deref(),
        std::env::var_os("SIGNAL_SETUP"),
        std::env::var_os("HOME"),
    ) {
        Ok(path) => path,
        Err(message) => {
            eprintln!("signal-app: {message}");
            return ExitCode::from(2);
        }
    };
    // Read here for the main window's size and to report problems on the
    // terminal too; the control thread reads it again as its own.
    let (setup, problems) = Setup::load(&path);
    for problem in &problems {
        eprintln!("signal-app: {problem}");
    }
    // ADR 0034: the menu's chords at start (the control thread reports the
    // file's problems and tells of every change).
    let keys = Keys::load(&keys_path(&path));
    // Absolute, because it becomes the Setup's last project, and
    // Signal.app opened from the Finder starts in `/`.
    let project = args
        .project
        .map(|dir| std::path::absolute(&dir).unwrap_or(dir));
    // Opened .signal files are unpacked under Application Support/Signal/Open
    // (beside the Setup's folder when HOME is not set).
    let open = open_root(std::env::var_os("HOME")).unwrap_or_else(|| path.with_file_name("Open"));
    // The bundle's ui/ (Contents/Resources/ui), else the repository's;
    // `SIGNAL_UI_DEV=<dir>` serves that folder instead and reloads every page
    // when a file in it changes (development: `./start.sh --dev`).
    let exe = std::env::current_exe().ok();
    let built = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../ui"));
    let ui_dev = std::env::var_os("SIGNAL_UI_DEV")
        .map(PathBuf::from)
        .filter(|dir| dir.join("signal-ui.js").is_file());
    let ui_dir = ui_dev
        .clone()
        .unwrap_or_else(|| signal_ui::library_dir(exe.as_deref(), built));

    // `./start.sh`'s request to quit without asking, beside the Setup.
    let restart_request = restart::request_path(&path);
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    if let Some(dir) = ui_dev {
        watch_ui(dir, event_loop.create_proxy());
    }
    let projects = event_loop.create_proxy();
    let keymaps = event_loop.create_proxy();
    let stopped = event_loop.create_proxy();
    let server = AppServer::start(AppConfig {
        setup_path: path,
        project,
        open_root: open,
        backend: Backend::CoreAudio,
        ui_dir,
        on_project: Some(Box::new(move |status| {
            let _ = projects.send_event(UserEvent::Project(status));
        })),
        on_keys: Some(Box::new(move |keys: &Keys| {
            let _ = keymaps.send_event(UserEvent::Keys(menu_chords(keys)));
        })),
        on_stopped: Some(Box::new(move |why| {
            let _ = stopped.send_event(UserEvent::Stopped(why));
        })),
    });
    let server = match server {
        Ok(server) => server,
        Err(error) => {
            eprintln!("signal-app: {error}");
            return ExitCode::FAILURE;
        }
    };

    let menu = match menu_bar(&menu_chords(&keys)) {
        Ok(menu) => menu,
        Err(error) => {
            eprintln!("signal-app: the menu bar was not built: {error}");
            return ExitCode::FAILURE;
        }
    };
    let menus = std::sync::Mutex::new(event_loop.create_proxy());
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if let Some(action) = MenuAction::of(event.id().as_ref())
            && let Ok(proxy) = menus.lock()
        {
            let _ = proxy.send_event(UserEvent::Menu(action));
        }
    }));

    let proxy = event_loop.create_proxy();
    let url = server.url().to_owned();
    let project = server.project();
    menu.set_project(project.as_ref());
    let mut windows = Windows {
        list: Vec::new(),
        front: Vec::new(),
        screens: screens(&event_loop),
        polled: Instant::now(),
        tracker: Tracker::new("", Instant::now()),
        dir: project.as_ref().map(|p| p.dir.clone()),
        project,
        origin: origin_of(&url).to_owned(),
        app_url: url,
        panel: server.panel_tokens().clone(),
        size: setup
            .window
            .map(|w| (f64::from(w.width), f64::from(w.height))),
        written: None,
        writing: None,
        settings: None,
        asking: false,
        sheet: None,
    };
    windows.tracker = Tracker::new(&windows.screens.key, Instant::now());
    let layout = windows.stored();
    windows.apply(&event_loop, &proxy, &layout);
    if windows.list.is_empty() {
        eprintln!("signal-app: no window opened");
        return ExitCode::FAILURE;
    }

    let mut server = Some(server);
    event_loop.run(move |event, target, control_flow| {
        *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(250));
        // What closes the app, and the prompt's route; the prompt's answer
        // when it was asked already.
        let mut answered = None;
        let quit = match event {
            // The application exists now: its menu bar is set.
            Event::NewEvents(StartCause::Init) => {
                menu.bar.init_for_nsapp();
                if let Some(window_menu) = &menu.windows {
                    window_menu.set_as_windows_menu_for_nsapp();
                }
                if let Some(help) = &menu.help {
                    help.set_as_help_menu_for_nsapp();
                }
                None
            }
            // ADR 0034: the keymap changed; the menu's chords follow it.
            Event::UserEvent(UserEvent::Keys(chords)) => {
                menu.set_chords(&chords);
                None
            }
            Event::UserEvent(UserEvent::Stopped(why)) => {
                eprintln!("signal-app: the control thread ended: {why}");
                if !windows.asking {
                    windows.ask(&proxy, stopped_alert(&why), Asked::Stopped);
                }
                None
            }
            Event::UserEvent(UserEvent::UiChanged) => {
                windows.reload_pages();
                None
            }
            Event::MainEventsCleared => {
                windows.poll(target, &proxy);
                windows.sheet_gone();
                windows.answered();
                if let Some(server) = server.as_ref() {
                    windows.save(server, false);
                }
                None
            }
            Event::WindowEvent {
                window_id, event, ..
            } => match event {
                // The Settings window is no project window: closing it
                // closes it, whatever else is open.
                WindowEvent::CloseRequested if windows.is_settings(window_id) => {
                    windows.settings = None;
                    None
                }
                _ if windows.is_settings(window_id) => None,
                // Closing a window just closes it; closing the last one
                // quits, as Signal's one window did.
                WindowEvent::CloseRequested if windows.list.len() > 1 => {
                    windows.list.retain(|w| w.window.id() != window_id);
                    windows.front.retain(|id| *id != window_id);
                    windows.tracker.change(Instant::now(), Change::Structure);
                    windows.tell_cards();
                    None
                }
                WindowEvent::CloseRequested => Some(QuitRoute::Window),
                WindowEvent::Focused(true) => {
                    windows.front.retain(|id| *id != window_id);
                    windows.front.insert(0, window_id);
                    None
                }
                WindowEvent::Resized(_) => {
                    let now = Instant::now();
                    // The person's resize (not the system's, not a fit):
                    // that window's size is theirs from now on.
                    if windows.tracker.change(now, Change::Geometry)
                        && let Some(i) = windows.index(Some(window_id))
                        && now >= windows.list[i].own_until
                    {
                        windows.list[i].sized = true;
                    }
                    None
                }
                WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
                    windows.tracker.change(Instant::now(), Change::Geometry);
                    None
                }
                _ => None,
            },
            Event::UserEvent(UserEvent::Menu(MenuAction::Quit)) => Some(QuitRoute::Menu),
            Event::UserEvent(UserEvent::Answered(asked, index, about)) => {
                windows.asking = false;
                windows.sheet = None;
                match (asked, server.as_ref()) {
                    // Asked about another project than the one open now: the
                    // answer is let go (asked again on the next request).
                    _ if about != windows.dir => None,
                    // The last window's close, while another window opened:
                    // nothing quits.
                    (Asked::Close(QuitRoute::Window), _) if windows.list.len() > 1 => None,
                    (Asked::Stopped, _) => (index == Some(0)).then_some(QuitRoute::Restart),
                    (Asked::Close(route), _) => {
                        answered = Some(sheet_answer(route, index));
                        Some(route)
                    }
                    (Asked::Open(path), Some(server)) => {
                        let answer = sheet_answer(QuitRoute::Open, index);
                        open_answered(server, &mut windows, target, &proxy, &path, answer);
                        None
                    }
                    (Asked::Revert, Some(server)) => {
                        let answer = index.and_then(RevertPrompt::of);
                        revert_answered(server, &mut windows, target, &proxy, answer);
                        None
                    }
                    (Asked::ResetLayout, _) => {
                        if index == Some(1) {
                            reset_layout(server.as_ref(), &mut windows, target, &proxy);
                        }
                        None
                    }
                    (Asked::Include(paths), Some(server)) => {
                        if let Some(path) = index.and_then(|i| paths.get(i)) {
                            open_project(server, &mut windows, target, &proxy, path);
                        }
                        None
                    }
                    _ => None,
                }
            }
            // The Dock's Quit or logout: termination is already decided.
            // `./start.sh` asks the same way after writing its request:
            // then nothing is asked (`signal_app::restart`).
            Event::LoopDestroyed
                if restart::requested(
                    &restart_request,
                    std::process::id(),
                    std::time::SystemTime::now(),
                ) =>
            {
                Some(QuitRoute::Restart)
            }
            Event::LoopDestroyed => Some(QuitRoute::Terminate),
            Event::UserEvent(UserEvent::Menu(MenuAction::NewMain)) => {
                windows.open_new(target, &proxy, WindowView::Main);
                None
            }
            Event::UserEvent(UserEvent::Menu(MenuAction::NewSchematic)) => {
                windows.open_new(target, &proxy, WindowView::Schematic);
                None
            }
            Event::UserEvent(UserEvent::Menu(MenuAction::NewPanel)) => {
                windows.open_new(target, &proxy, WindowView::Panel);
                None
            }
            // ADR 0034: Settings… and Help ▸ Keyboard Shortcuts.
            Event::UserEvent(UserEvent::Menu(MenuAction::Settings)) => {
                windows.open_settings(target, &proxy, false);
                None
            }
            Event::UserEvent(UserEvent::Menu(MenuAction::KeysHelp)) => {
                windows.open_settings(target, &proxy, true);
                None
            }
            Event::UserEvent(UserEvent::Menu(MenuAction::ResetLayout)) => {
                windows.ask(&proxy, reset_alert(), Asked::ResetLayout);
                None
            }
            // Open…: the system's chooser; a choice opens as a drop does, a
            // cancel does nothing.
            Event::UserEvent(UserEvent::Menu(MenuAction::Open))
                if MainThreadMarker::new().is_some() =>
            {
                choose_project(&proxy, Choice::Open);
                None
            }
            Event::UserEvent(UserEvent::Chosen(choice, path)) => {
                match (choice, path, server.as_ref()) {
                    (Choice::Open, Some(path), Some(server)) => {
                        open_project(server, &mut windows, target, &proxy, &path);
                    }
                    (Choice::SaveAs, Some(file), Some(server)) => {
                        save_as(server, &mut windows, target, &proxy, file);
                    }
                    (Choice::Folder { window, id, export }, path, _) => {
                        windows.folder_chosen(window, id, export, path);
                    }
                    _ => {}
                }
                None
            }
            Event::UserEvent(UserEvent::Menu(MenuAction::OpenIncluded))
                if MainThreadMarker::new().is_some() =>
            {
                if let Some(server) = server.as_ref() {
                    open_included(server, &mut windows, target, &proxy);
                }
                None
            }
            Event::UserEvent(UserEvent::Menu(MenuAction::SaveAs)) => {
                if let Some(server) = server.as_ref() {
                    // The name only: never waits for a save still running.
                    let name = default_save_name(server.project_shown().as_ref());
                    choose_save(&name, &proxy);
                }
                None
            }
            Event::UserEvent(UserEvent::Menu(MenuAction::Revert)) => {
                if let Some(server) = server.as_ref() {
                    revert(server, &mut windows, &proxy);
                }
                None
            }
            Event::UserEvent(UserEvent::Menu(action)) => {
                if let Some(script) = action.page_script() {
                    windows.in_main(target, &proxy, script);
                }
                None
            }
            Event::UserEvent(UserEvent::Dropped(path)) => {
                if let Some(server) = server.as_ref() {
                    open_project(server, &mut windows, target, &proxy, &path);
                }
                None
            }
            // A .signal double-clicked in the Finder (or dropped on the Dock
            // icon): tao's open-file event.
            Event::Opened { urls } => {
                let path = urls.iter().find_map(|url| url.to_file_path().ok());
                if let (Some(path), Some(server)) = (path, server.as_ref()) {
                    open_project(server, &mut windows, target, &proxy, &path);
                }
                None
            }
            Event::UserEvent(UserEvent::Project(status)) => {
                menu.set_project(status.as_ref());
                let dir = status.as_ref().map(|s| s.dir.clone());
                let old = std::mem::replace(&mut windows.project, status);
                windows.titles();
                windows.rescope();
                // Another project: its layout for these screens.
                if dir.is_some() && dir != windows.dir {
                    windows.flush_to(old.as_ref());
                    windows.dir = dir;
                    let layout = windows.stored();
                    windows.apply(target, &proxy, &layout);
                }
                None
            }
            Event::UserEvent(UserEvent::Page(id, text)) => {
                windows.page(target, &proxy, id, &text);
                None
            }
            _ => None,
        };
        let Some(route) = quit else {
            return;
        };
        let Some(running) = server.as_ref() else {
            return;
        };
        // The layout's last change first, so the prompt asks about it too.
        windows.save(running, true);
        let Some(discard) = closing(running, &mut windows, target, &proxy, route, answered) else {
            return;
        };
        let size = windows.main_size();
        if let Some(mut server) = server.take() {
            server.exit(size, discard);
        }
        *control_flow = ControlFlow::Exit;
    })
}

/// Development (`SIGNAL_UI_DEV`): polls the UI library's files every 200 ms
/// and asks for a reload of every page when one changed, was added or removed.
fn watch_ui(dir: PathBuf, proxy: tao::event_loop::EventLoopProxy<UserEvent>) {
    fn stamp(dir: &Path, into: &mut Vec<(PathBuf, std::time::SystemTime)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stamp(&path, into);
            } else if let Ok(modified) = meta.modified() {
                into.push((path, modified));
            }
        }
    }
    let scan = move || {
        let mut files = Vec::new();
        stamp(&dir, &mut files);
        files.sort();
        files
    };
    let spawned = std::thread::Builder::new()
        .name("ui-dev-watch".into())
        .spawn(move || {
            let mut last = scan();
            loop {
                std::thread::sleep(Duration::from_millis(200));
                let now = scan();
                if now != last {
                    last = now;
                    if proxy.send_event(UserEvent::UiChanged).is_err() {
                        return;
                    }
                }
            }
        });
    if let Err(error) = spawned {
        eprintln!("signal-app: the UI watch did not start: {error}");
    }
}
