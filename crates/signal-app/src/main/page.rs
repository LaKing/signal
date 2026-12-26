//! One window's page: its web view and what it asks of the app.

use std::time::Instant;

use serde_json::Value;
use signal_app::layout::{Change, ViewState, WindowView, centred, holder, labels};
use signal_app::window::MenuAction;
use tao::window::WindowId;

use super::dialogs::{choose_folder_to_save, choose_project};
use super::windows::Windows;
use super::{Choice, PANEL_SIZE, Proxy, Target, UserEvent, view_script};

impl Windows {
    /// The window's page said `text`.
    pub(super) fn page(&mut self, target: &Target, proxy: &Proxy, id: WindowId, text: &str) {
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            return;
        };
        // ADR 0034: a menu command's other chord, pressed in any window
        // (the native menu takes the first): as if its item were chosen.
        if message.get("type").and_then(Value::as_str) == Some("menu.run") {
            if let Some(action) = message
                .get("command")
                .and_then(Value::as_str)
                .and_then(MenuAction::of_command)
            {
                let _ = proxy.send_event(UserEvent::Menu(action));
            }
            return;
        }
        let Some(index) = self.index(Some(id)) else {
            return;
        };
        let card = message
            .get("card")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let size = message.get("size").and_then(|size| {
            let w = size.get("width")?.as_f64()?;
            let h = size.get("height")?.as_f64()?;
            (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
        });
        match (message.get("type").and_then(Value::as_str), card) {
            (Some("window.ready"), _) => {
                let layout = self.layout();
                let script = Self::cards_script(index, &layout, &labels(&layout));
                let shown = &mut self.list[index];
                shown.ready = true;
                if let Some(script) = script {
                    shown.run(&script);
                }
                // ADR 0047 §3, §5: the window's kept view state (its layer, the plate's scale).
                if !shown.state.is_default() {
                    shown.run(&view_script(&shown.state));
                }
                for script in std::mem::take(&mut shown.pending) {
                    shown.run(&script);
                }
            }
            (Some("card.move"), Some(card)) => {
                let to = message.get("to");
                match to.and_then(Value::as_str) {
                    Some("here") => self.move_to(&card, index),
                    Some("main") => {
                        let main = self
                            .front_index(WindowView::Main)
                            .or_else(|| self.open_new(target, proxy, WindowView::Main));
                        if let Some(main) = main {
                            self.move_to(&card, main);
                        }
                    }
                    Some("new") => {
                        let screen = self.layout().windows.get(index).map_or(0, |w| w.screen);
                        let size = size.unwrap_or(PANEL_SIZE);
                        let window = centred(WindowView::Panel, size, screen, &self.screens);
                        self.new_window_with(target, proxy, &card, window);
                    }
                    _ => {
                        if let Some(to) = to
                            .and_then(Value::as_u64)
                            .and_then(|i| usize::try_from(i).ok())
                        {
                            self.move_to(&card, to);
                        }
                    }
                }
            }
            (Some("window.show"), Some(card)) => {
                if let Some(at) = holder(&self.layout(), &card)
                    && let Some(shown) = self.list.get(at)
                {
                    shown.window.set_minimized(false);
                    shown.window.set_focus();
                }
            }
            // ADR 0051 §10: a folder for an instrument's export or import,
            // from the system's chooser; the answer goes back to the page.
            (Some("folder.choose"), _) => {
                let purpose = message.get("purpose").and_then(Value::as_str).unwrap_or("");
                let name = message
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("instrument");
                let choice = Choice::Folder {
                    window: id,
                    id: message.get("id").cloned().unwrap_or(Value::Null),
                    export: purpose == "export",
                };
                if purpose == "export" {
                    choose_folder_to_save(name, proxy, choice);
                } else {
                    choose_project(proxy, choice);
                }
            }
            (Some("window.fit"), _) => {
                let height = message.get("height").and_then(Value::as_f64);
                self.fit(index, height);
            }
            // ADR 0047 §3, §5: the page's view state, kept in `ui/windows.toml` as the window's place is.
            (Some("view.state"), _) => {
                let state = ViewState::from_json(message.get("state").unwrap_or(&Value::Null));
                if self.list[index].state != state {
                    self.list[index].state = state;
                    self.tracker.change(Instant::now(), Change::Structure);
                }
            }
            _ => {}
        }
    }
}
