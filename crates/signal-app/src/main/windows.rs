//! The windows and what each shows.

use std::path::{Path, PathBuf};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSAlert, NSWindow};
use serde_json::{Value, json};
use signal_app::layout::{
    CardMove, Change, Layout, LayoutWindow, Screens, Seen, Tracker, ViewState, WindowView, centred,
    default_layout, fit_height, held, holder, labels, move_card, place, read_layout, record,
    similar, write_layout,
};
use signal_app::server::{AppServer, WindowsEdit};
use signal_app::window::{
    NATIVE_MENU_SCRIPT, SETTINGS_TITLE, may_navigate, page_url, panel_page_url, settings_path,
    view_path, view_title, window_of, window_title,
};
use signal_ui::{PanelTokens, ProjectStatus, WINDOWS_FILE};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::window::{Fullscreen, WindowBuilder, WindowId};
use wry::{DragDropEvent, WebViewBuilder};

use super::dialogs::begin_alert;
use super::{
    Answer, Asked, PANEL_SIZE, Proxy, SCHEMATIC_SIZE, SCREEN_POLL, SETTINGS_SIZE, Target,
    UserEvent, event_script, screens, view_script,
};

/// One open window.
pub(super) struct Shown {
    view: WindowView,
    /// A panel window's cards (membership: they show at their plate places).
    cards: Vec<String>,
    // Before `window`: fields drop in order, so the WebView goes first.
    webview: wry::WebView,
    pub(super) window: tao::window::Window,
    /// Its page said `window.ready` (it listens for `signal-window`).
    pub(super) ready: bool,
    /// Scripts to run once it is ready (a menu action for a main window
    /// opened for it).
    pub(super) pending: Vec<String>,
    /// The person resized it: its size is theirs, never fitted.
    pub(super) sized: bool,
    /// Its cards changed: its page's next `window.fit` sizes it.
    pub(super) fit: bool,
    /// Until then, its resizes are the app's own (a fit).
    pub(super) own_until: Instant,
    /// What its page shows of the device (ADR 0047 §3, §5): the page's
    /// `view.state`, told back to it (`signal-view`) when it is ready.
    pub(super) state: ViewState,
    /// A panel window's: the project's panel token its page was loaded
    /// with (ADR 0053), loaded again with the next project's.
    token: Option<String>,
}

impl Shown {
    /// Its frame's corner and content's size, in the desktop's points.
    fn frame(&self) -> ((f64, f64), (f64, f64)) {
        let scale = self.window.scale_factor();
        let at = self
            .window
            .outer_position()
            .map(|p| p.to_logical::<f64>(scale))
            .map_or((0.0, 0.0), |p| (p.x, p.y));
        let size = self.window.inner_size().to_logical::<f64>(scale);
        (at, (size.width, size.height))
    }

    pub(super) fn fullscreen(&self) -> bool {
        self.window.fullscreen().is_some()
    }

    /// Full screen (natively, on its screen) or not, as `want` says.
    fn set_fullscreen(&self, want: bool) {
        if want != self.fullscreen() {
            self.window
                .set_fullscreen(want.then_some(Fullscreen::Borderless(None)));
        }
    }

    pub(super) fn run(&self, script: &str) {
        if let Err(error) = self.webview.evaluate_script(script) {
            eprintln!("signal-app: {error}");
        }
    }
}

/// The open windows and their layout (ADR 0032).
pub(super) struct Windows {
    pub(super) list: Vec<Shown>,
    /// The windows, the most recently focused first.
    pub(super) front: Vec<WindowId>,
    pub(super) screens: Screens,
    pub(super) polled: Instant,
    /// The project whose `ui/windows.toml` holds the layout.
    pub(super) dir: Option<PathBuf>,
    pub(super) project: Option<ProjectStatus>,
    pub(super) app_url: String,
    /// The open project's panel tokens, for panel windows (ADR 0053).
    pub(super) panel: PanelTokens,
    pub(super) origin: String,
    /// The Setup's `[window]`: the default main window's size.
    pub(super) size: Option<(f64, f64)>,
    /// When to write (the screens' key, the person's changes, the guard).
    pub(super) tracker: Tracker,
    /// The layout as last read or written for the key.
    pub(super) written: Option<Layout>,
    /// A write under way: its answer, the layout written and when it was
    /// asked.
    pub(super) writing: Option<(Answer, Layout, Instant)>,
    /// The Settings window (ADR 0034), when open: no project window, never
    /// in the layout.
    pub(super) settings: Option<Settings>,
    /// An alert is showing ([`begin_alert`]): nothing else is asked, and
    /// no other project opened, until it is answered.
    pub(super) asking: bool,
    /// The window the alert's sheet is attached to: when it is gone (a
    /// layout applied, say) with no answer, nothing is asking any more.
    pub(super) sheet: Option<Retained<NSWindow>>,
}

/// The Settings window: its WebView and window (dropped in this order).
pub(super) struct Settings {
    webview: wry::WebView,
    pub(super) window: tao::window::Window,
}

impl Windows {
    /// Reloads every window's page and the Settings window (`SIGNAL_UI_DEV`).
    pub(super) fn reload_pages(&self) {
        for shown in &self.list {
            shown.run("location.reload()");
        }
        if let Some(settings) = &self.settings
            && let Err(error) = settings.webview.evaluate_script("location.reload()")
        {
            eprintln!("signal-app: {error}");
        }
    }

    /// Opens a window of `view` holding `cards` at `at`.
    pub(super) fn open(
        &mut self,
        target: &Target,
        proxy: &Proxy,
        view: WindowView,
        cards: Vec<String>,
        at: &LayoutWindow,
    ) -> Result<usize, String> {
        let placed = place(at, &self.screens);
        let window = WindowBuilder::new()
            .with_title(view_title(view, self.project.as_ref()))
            .with_inner_size(LogicalSize::new(placed.width, placed.height))
            .with_position(LogicalPosition::new(placed.x, placed.y))
            // The main window opens maximized (the owner's, 2026-11-01); its
            // laid-out size is what it returns to when un-maximized.
            .with_maximized(view == WindowView::Main)
            .build(target)
            .map_err(|error| format!("the window did not open: {error}"))?;
        let id = window.id();
        let origin = self.origin.clone();
        let drops = proxy.clone();
        let pages = proxy.clone();
        // ADR 0053: a panel window runs the project's own page, so it holds
        // the project's panel token, never the session token.
        let token = (view == WindowView::Panel)
            .then(|| self.panel.token())
            .flatten();
        let url = match view {
            WindowView::Panel => panel_page_url(&self.app_url, view_path(view), token.as_deref()),
            _ => page_url(&self.app_url, view_path(view)),
        };
        let webview = WebViewBuilder::new()
            .with_url(url)
            // The page leaves the menu's shortcuts to the native menu.
            .with_initialization_script(NATIVE_MENU_SCRIPT)
            .with_navigation_handler(move |to| may_navigate(&to, &origin))
            .with_ipc_handler(move |request: wry::http::Request<String>| {
                let _ = pages.send_event(UserEvent::Page(id, request.into_body()));
            })
            .with_drag_drop_handler(move |event| {
                if let DragDropEvent::Drop { paths, .. } = event
                    && let Some(path) = paths.into_iter().next()
                {
                    let _ = drops.send_event(UserEvent::Dropped(path));
                }
                // The server opens what was dropped; nothing is navigated to.
                true
            })
            .build(&window)
            .map_err(|error| format!("the WebView did not open: {error}"))?;
        self.list.push(Shown {
            view,
            cards,
            window,
            webview,
            ready: false,
            pending: Vec::new(),
            sized: false,
            fit: false,
            own_until: Instant::now(),
            state: at.state.clone(),
            token,
        });
        self.front.insert(0, id);
        if at.fullscreen
            && let Some(shown) = self.list.last()
        {
            shown.set_fullscreen(true);
        }
        self.tracker.change(Instant::now(), Change::Structure);
        Ok(self.list.len() - 1)
    }

    /// Whether `id` is the Settings window's.
    pub(super) fn is_settings(&self, id: WindowId) -> bool {
        self.settings.as_ref().is_some_and(|s| s.window.id() == id)
    }

    /// Shows the Settings window (ADR 0034), opening it on the front
    /// window's screen; `reference`: its shortcuts as a reference.
    pub(super) fn open_settings(&mut self, target: &Target, proxy: &Proxy, reference: bool) {
        if let Some(settings) = &self.settings {
            let view = if reference { "reference" } else { "edit" };
            let script = event_script("signal-settings", &json!({ "view": view }));
            if let Err(error) = settings.webview.evaluate_script(&script) {
                eprintln!("signal-app: {error}");
            }
            settings.window.set_minimized(false);
            settings.window.set_focus();
            return;
        }
        let screen = self.front_screen();
        let at = centred(WindowView::Panel, SETTINGS_SIZE, screen, &self.screens);
        let placed = place(&at, &self.screens);
        let window = match WindowBuilder::new()
            .with_title(SETTINGS_TITLE)
            .with_inner_size(LogicalSize::new(SETTINGS_SIZE.0, SETTINGS_SIZE.1))
            .with_position(LogicalPosition::new(placed.x, placed.y))
            .build(target)
        {
            Ok(window) => window,
            Err(error) => {
                eprintln!("signal-app: the Settings window did not open: {error}");
                return;
            }
        };
        let id = window.id();
        let origin = self.origin.clone();
        let pages = proxy.clone();
        let webview = WebViewBuilder::new()
            .with_url(page_url(&self.app_url, settings_path(reference)))
            .with_initialization_script(NATIVE_MENU_SCRIPT)
            .with_navigation_handler(move |to| may_navigate(&to, &origin))
            .with_ipc_handler(move |request: wry::http::Request<String>| {
                let _ = pages.send_event(UserEvent::Page(id, request.into_body()));
            })
            .build(&window);
        match webview {
            Ok(webview) => self.settings = Some(Settings { webview, window }),
            Err(error) => eprintln!("signal-app: the Settings page did not open: {error}"),
        }
    }

    /// A new window of `view` near the front window, on its screen.
    pub(super) fn open_new(
        &mut self,
        target: &Target,
        proxy: &Proxy,
        view: WindowView,
    ) -> Option<usize> {
        let at = match view {
            WindowView::Main => default_layout(&self.screens, self.size).windows.remove(0),
            // On the front window's screen, in the middle.
            _ => {
                let size = if view == WindowView::Panel {
                    PANEL_SIZE
                } else {
                    SCHEMATIC_SIZE
                };
                let screen = self.front_screen();
                centred(view, size, screen, &self.screens)
            }
        };
        match self.open(target, proxy, view, Vec::new(), &at) {
            Ok(index) => Some(index),
            Err(error) => {
                eprintln!("signal-app: {error}");
                None
            }
        }
    }

    /// The screen of the front window (the main screen without one).
    fn front_screen(&self) -> usize {
        self.index(self.front.first().copied())
            .and_then(|i| self.layout().windows.get(i).map(|w| w.screen))
            .unwrap_or(self.screens.primary)
    }

    pub(super) fn index(&self, id: Option<WindowId>) -> Option<usize> {
        id.and_then(|id| self.list.iter().position(|w| w.window.id() == id))
    }

    /// The layout the windows have now.
    pub(super) fn layout(&self) -> Layout {
        Layout {
            windows: self
                .list
                .iter()
                .map(|shown| {
                    let (at, size) = shown.frame();
                    let cards = match shown.view {
                        WindowView::Schematic => Vec::new(),
                        _ => shown.cards.clone(),
                    };
                    LayoutWindow {
                        fullscreen: shown.fullscreen(),
                        state: shown.state.clone(),
                        ..record(shown.view, cards, at, size, &self.screens)
                    }
                })
                .collect(),
        }
    }

    /// The layout of the project for the screens now: its entry for their
    /// key, else the default state.
    pub(super) fn stored(&self) -> Layout {
        let text = self
            .dir
            .as_ref()
            .and_then(|dir| signal_project::read_regular_to_string(dir.join(WINDOWS_FILE)).ok())
            .unwrap_or_default();
        match read_layout(&text, &self.screens.key) {
            Ok(Some(layout)) if !layout.windows.is_empty() => layout,
            Ok(_) => default_layout(&self.screens, self.size),
            Err(problem) => {
                eprintln!("signal-app: {WINDOWS_FILE}: {problem}; the default layout");
                default_layout(&self.screens, self.size)
            }
        }
    }

    /// Shows `layout`: each of its windows reuses an open window of the
    /// same view (its page kept), moved there, or opens; the others close.
    pub(super) fn apply(&mut self, target: &Target, proxy: &Proxy, layout: &Layout) {
        let mut old: Vec<Option<Shown>> = std::mem::take(&mut self.list)
            .into_iter()
            .map(Some)
            .collect();
        let mut kept: Vec<Shown> = Vec::new();
        let mut opened: Vec<&LayoutWindow> = Vec::new();
        for want in &layout.windows {
            let reuse = old
                .iter_mut()
                .find(|w| w.as_ref().is_some_and(|w| w.view == want.view))
                .and_then(Option::take);
            match reuse {
                Some(mut shown) => {
                    shown.set_fullscreen(false);
                    let placed = place(want, &self.screens);
                    shown
                        .window
                        .set_outer_position(LogicalPosition::new(placed.x, placed.y));
                    shown
                        .window
                        .set_inner_size(LogicalSize::new(placed.width, placed.height));
                    shown.cards = want.cards.clone();
                    if shown.state != want.state {
                        shown.state = want.state.clone();
                        if shown.ready {
                            shown.run(&view_script(&shown.state));
                        }
                    }
                    if want.fullscreen {
                        shown.set_fullscreen(true);
                    }
                    kept.push(shown);
                }
                None => opened.push(want),
            }
        }
        // What is left closes (dropped).
        drop(old);
        self.list = kept;
        for want in opened {
            if let Err(error) = self.open(target, proxy, want.view, want.cards.clone(), want) {
                eprintln!("signal-app: {error}");
            }
        }
        let open: Vec<WindowId> = self.list.iter().map(|w| w.window.id()).collect();
        self.front.retain(|id| open.contains(id));
        self.written = Some(layout.clone());
        self.tracker.applied(Instant::now());
        self.tell_cards();
    }

    /// ADR 0053: every panel window whose page holds another project's panel
    /// token (or none) loads again with the open project's; it says
    /// `window.ready` again and is told its cards then.
    pub(super) fn rescope(&mut self) {
        let now = self.panel.token();
        for shown in &mut self.list {
            if shown.view != WindowView::Panel || shown.token == now {
                continue;
            }
            let url = panel_page_url(&self.app_url, view_path(shown.view), now.as_deref());
            match shown.webview.load_url(&url) {
                Ok(()) => {
                    shown.token.clone_from(&now);
                    shown.ready = false;
                }
                Err(error) => eprintln!("signal-app: {error}"),
            }
        }
    }

    /// Tells every ready page which cards it shows.
    pub(super) fn tell_cards(&self) {
        let layout = self.layout();
        let names = labels(&layout);
        for (index, shown) in self.list.iter().enumerate() {
            shown.window.set_title(&window_title(
                shown.view,
                names.get(index).map_or("", String::as_str),
                self.project.as_ref(),
            ));
            if shown.ready
                && let Some(script) = Self::cards_script(index, &layout, &names)
            {
                shown.run(&script);
            }
        }
    }

    /// What window `index` of `layout` shows (`signal-window`): its cards,
    /// a main window's held ones with where they are, and the windows its
    /// cards may move to.
    pub(super) fn cards_script(index: usize, layout: &Layout, names: &[String]) -> Option<String> {
        let window = layout.windows.get(index)?;
        let targets: Vec<Value> = layout
            .windows
            .iter()
            .enumerate()
            .filter(|(i, w)| *i != index && w.view != WindowView::Schematic)
            .map(|(i, _)| json!({"index": i, "label": names.get(i)}))
            .collect();
        let detail = match window.view {
            WindowView::Schematic => return None,
            WindowView::Panel => {
                json!({"view": "panel", "cards": window.cards, "targets": targets})
            }
            WindowView::Main => {
                let held: Vec<Value> = held(layout)
                    .into_iter()
                    .map(|card| {
                        let at = holder(layout, &card).and_then(|i| names.get(i));
                        json!({"card": card, "where": at})
                    })
                    .collect();
                json!({"view": "main", "held": held, "targets": targets})
            }
        };
        Some(event_script("signal-window", &detail))
    }

    /// Runs `script` in a main window's page (the front one), opening one
    /// for it when there is none.
    pub(super) fn in_main(&mut self, target: &Target, proxy: &Proxy, script: String) {
        let front = self
            .front
            .iter()
            .filter_map(|id| self.index(Some(*id)))
            .find(|&i| self.list[i].view == WindowView::Main)
            .or_else(|| self.list.iter().position(|w| w.view == WindowView::Main));
        let index = match front {
            Some(index) => Some(index),
            None => self.open_new(target, proxy, WindowView::Main),
        };
        if let Some(shown) = index.and_then(|i| self.list.get_mut(i)) {
            if shown.ready {
                shown.run(&script);
            } else {
                shown.pending.push(script);
            }
        }
    }

    /// Hands `text` to a main window's page as the window event `event` (a
    /// notice or an error, shown where the app shows its messages).
    pub(super) fn tell(&mut self, target: &Target, proxy: &Proxy, event: &str, text: &str) {
        self.in_main(target, proxy, event_script(event, &json!(text)));
    }

    /// The edit of `ui/windows.toml` that writes `layout` for the key now:
    /// its entry, removed when it is the default state.
    fn edit_for(&self, layout: &Layout) -> WindowsEdit {
        let key = self.screens.key.clone();
        let entry =
            (!similar(layout, &default_layout(&self.screens, self.size))).then(|| layout.clone());
        Box::new(move |text: &str| write_layout(text, &key, entry.as_ref()))
    }

    /// Writes the layout when the person changed it and it settled
    /// (`Tracker::due`), without waiting for the answer, which
    /// [`Self::answered`] takes; `force` (Quit, opening another project)
    /// does not wait for it to settle, and waits for the write.
    pub(super) fn save(&mut self, server: &AppServer, force: bool) {
        let now = Instant::now();
        if force && let Some((answer, layout, asked)) = self.writing.take() {
            let answer = answer.recv_timeout(Duration::from_secs(5));
            self.answer(answer.ok(), layout, asked);
        }
        if self.writing.is_some() || !self.tracker.due(now, force) {
            return;
        }
        let layout = self.layout();
        let Some(dir) = self.dir.clone() else {
            self.tracker.written(now);
            return;
        };
        if self.written.as_ref().is_some_and(|w| similar(w, &layout)) {
            self.tracker.written(now);
            return;
        }
        let edit = self.edit_for(&layout);
        if force {
            let answer = server.write_windows(&dir, edit);
            self.answer(Some(answer), layout, now);
        } else {
            self.writing = Some((server.write_windows_later(&dir, edit), layout, now));
        }
    }

    /// A write's answer, if it came.
    pub(super) fn answered(&mut self) {
        let Some((answer, ..)) = &self.writing else {
            return;
        };
        let answer = match answer.try_recv() {
            Ok(answer) => Some(answer),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        if let Some((_, layout, asked)) = self.writing.take() {
            self.answer(answer, layout, asked);
        }
    }

    /// What a write answered: written, or tried again once settled anew
    /// (the failure goes to the log).
    pub(super) fn answer(
        &mut self,
        answer: Option<Result<(), String>>,
        layout: Layout,
        asked: Instant,
    ) {
        match answer {
            Some(Ok(())) => {
                self.written = Some(layout);
                self.tracker.written(asked);
            }
            Some(Err(message)) => {
                eprintln!("signal-app: {message}");
                self.tracker.failed(asked, Instant::now());
            }
            None => {
                eprintln!("signal-app: {WINDOWS_FILE} was not written: no answer");
                self.tracker.failed(asked, Instant::now());
            }
        }
    }

    /// Another project was opened from a page (the menu writes first): the
    /// layout's pending change goes into the project it was of, directly,
    /// since the control thread serves the new one now: a folder project,
    /// whose folder stays (a `.signal` project's working folder closed with
    /// its document).
    pub(super) fn flush_to(&mut self, old: Option<&ProjectStatus>) {
        let now = Instant::now();
        let Some(old) = old.filter(|p| p.file.is_none() && p.dir.is_dir()) else {
            return;
        };
        if !self.tracker.due(now, true) {
            return;
        }
        let layout = self.layout();
        if self.written.as_ref().is_some_and(|w| similar(w, &layout)) {
            return;
        }
        let path = old.dir.join(WINDOWS_FILE);
        // Read, edited and written under the project's writer lock (ADR 0040).
        let lock = signal_project::transaction::ProjectLock::acquire(&old.dir);
        if let Err(error) = &lock {
            eprintln!("signal-app: {} was not written: {error}", path.display());
            return;
        }
        // Edited again if it changes before the rename.
        let edit = self.edit_for(&layout);
        let written = signal_project::transaction::edit_text(&path, |text| {
            edit(text).map(|after| (after != text).then_some(after))
        });
        if let Err(message) = written {
            eprintln!("signal-app: {} was not written: {message}", path.display());
        }
        self.tracker.written(now);
    }

    /// Looks at the screens (once a second): another configuration, once
    /// stable (`Tracker::screens`), shows its layout; meanwhile nothing is
    /// applied or written.
    pub(super) fn poll(&mut self, target: &Target, proxy: &Proxy) {
        if self.polled.elapsed() < SCREEN_POLL {
            return;
        }
        let now = Instant::now();
        self.polled = now;
        let seen = screens(target);
        let key = (!seen.screens.is_empty()).then_some(seen.key.as_str());
        match self.tracker.screens(now, key) {
            Seen::Same => self.screens = seen,
            Seen::Waiting => {}
            Seen::Switch => {
                self.screens = seen;
                let layout = self.stored();
                self.apply(target, proxy, &layout);
            }
        }
    }

    /// Shows `alert` asking `asked` ([`begin_alert`]), unless another alert
    /// is showing (the request is dropped: one question at a time) or there
    /// is none (off the main thread).
    pub(super) fn ask(&mut self, proxy: &Proxy, alert: Option<Retained<NSAlert>>, asked: Asked) {
        let (Some(alert), Some(mtm)) = (alert, MainThreadMarker::new()) else {
            return;
        };
        if self.asking {
            return;
        }
        self.asking = true;
        self.sheet = begin_alert(&alert, mtm, proxy, asked, self.dir.clone());
    }

    /// Whether the alert's sheet went with its window, unanswered.
    pub(super) fn sheet_gone(&mut self) {
        if self.sheet.as_ref().is_some_and(|w| !w.isVisible()) {
            self.asking = false;
            self.sheet = None;
        }
    }

    /// The answer to a page's `folder.choose`: the folder chosen (an import's
    /// `project.toml` names its folder; another file is none), or null.
    pub(super) fn folder_chosen(
        &mut self,
        window: WindowId,
        id: Value,
        export: bool,
        path: Option<PathBuf>,
    ) {
        let chosen = if export {
            path
        } else {
            path.and_then(|path| {
                if path.is_dir() {
                    Some(path)
                } else if path.file_name().is_some_and(|n| n == "project.toml") {
                    path.parent().map(Path::to_owned)
                } else {
                    None
                }
            })
        };
        let Some(index) = self.index(Some(window)) else {
            return;
        };
        let detail = serde_json::json!({
            "id": id,
            "path": chosen.map(|p| p.display().to_string()),
        });
        self.list[index].run(&format!(
            "window.dispatchEvent(new CustomEvent('signal-folder', {{ detail: {detail} }}))"
        ));
    }

    /// Moves `card` into window `to`, at its end.
    pub(super) fn move_to(&mut self, card: &str, to: usize) {
        let mut layout = self.layout();
        if move_card(&mut layout, card, CardMove::Into(to)) {
            self.cards_from(&layout);
        }
    }

    /// The front window of `view`, else the first.
    pub(super) fn front_index(&self, view: WindowView) -> Option<usize> {
        self.front
            .iter()
            .filter_map(|id| self.index(Some(*id)))
            .find(|&i| self.list[i].view == view)
            .or_else(|| self.list.iter().position(|w| w.view == view))
    }

    /// Opens a panel window laid out as `window` holding `card`.
    pub(super) fn new_window_with(
        &mut self,
        target: &Target,
        proxy: &Proxy,
        card: &str,
        window: LayoutWindow,
    ) {
        let mut layout = self.layout();
        if move_card(&mut layout, card, CardMove::New(window.clone())) {
            self.cards_from(&layout);
            if let Err(error) = self.open(
                target,
                proxy,
                WindowView::Panel,
                vec![card.to_owned()],
                &window,
            ) {
                eprintln!("signal-app: {error}");
            }
            self.tell_cards();
        }
    }

    /// Window `index`'s page measured its content `height`: a panel window
    /// whose cards changed, and that the person has not resized, fits it.
    pub(super) fn fit(&mut self, index: usize, height: Option<f64>) {
        let layout = self.layout();
        let (Some(height), Some(window), Some(shown)) =
            (height, layout.windows.get(index), self.list.get_mut(index))
        else {
            return;
        };
        if !shown.fit || shown.sized || shown.view != WindowView::Panel || shown.fullscreen() {
            return;
        }
        shown.fit = false;
        let height = fit_height(window, height, &self.screens);
        if (height - window.height).abs() >= 2.0 {
            shown.own_until = Instant::now() + Duration::from_secs(1);
            shown
                .window
                .set_inner_size(LogicalSize::new(window.width, height));
        }
    }

    /// Takes the cards of `layout`'s windows (by index; a new window at its
    /// end is opened by the caller) and tells the pages.
    fn cards_from(&mut self, layout: &Layout) {
        for (shown, window) in self.list.iter_mut().zip(&layout.windows) {
            if shown.cards != window.cards {
                shown.fit = true;
            }
            shown.cards = window.cards.clone();
        }
        self.tracker.change(Instant::now(), Change::Structure);
        self.tell_cards();
    }

    /// The titles, after the project or its edited state changed.
    pub(super) fn titles(&self) {
        let names = labels(&self.layout());
        for (shown, name) in self.list.iter().zip(&names) {
            shown
                .window
                .set_title(&window_title(shown.view, name, self.project.as_ref()));
        }
    }

    /// The default main window's size for the Setup: the first main
    /// window's, in points.
    pub(super) fn main_size(&self) -> Option<signal_app::setup::Window> {
        let shown = self.list.iter().find(|w| w.view == WindowView::Main)?;
        let (_, (width, height)) = shown.frame();
        window_of(width, height)
    }
}
