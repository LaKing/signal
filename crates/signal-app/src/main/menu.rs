//! The menu bar.

use muda::accelerator::KeyAccelerator;
use muda::{AboutMetadata, IsMenuItem, Menu, PredefinedMenuItem, Submenu};
use signal_app::window::{HELP_MENU, MENU_BAR, MenuAction, MenuItem, WINDOW_MENU, can_revert};
use signal_ui::ProjectStatus;

/// The menu bar as built: the bar, its Window and Help menus, and Signal's
/// own items, whose chords follow the keymap.
pub(super) struct MenuBar {
    pub(super) bar: Menu,
    pub(super) windows: Option<Submenu>,
    pub(super) help: Option<Submenu>,
    items: Vec<(MenuAction, muda::MenuItem)>,
}

impl MenuBar {
    /// Gives each of Signal's own items its chord (ADR 0034); a chord
    /// `muda` does not take is reported and left off.
    pub(super) fn set_chords(&self, chords: &[(MenuAction, Option<String>)]) {
        for (action, item) in &self.items {
            let chord = chords
                .iter()
                .find(|(a, _)| a == action)
                .and_then(|(_, c)| c.as_deref());
            let accelerator = chord.and_then(|text| match text.parse::<KeyAccelerator>() {
                Ok(accelerator) => Some(accelerator),
                Err(error) => {
                    eprintln!(
                        "signal-app: the menu cannot show {text} for {}: {error}",
                        action.command()
                    );
                    None
                }
            });
            if let Err(error) = item.set_key_accelerator(accelerator) {
                eprintln!("signal-app: {}: {error}", action.command());
            }
        }
    }

    /// Enables Revert to Saved… while `project` has changes to let go
    /// (`window::can_revert`).
    pub(super) fn set_project(&self, project: Option<&ProjectStatus>) {
        let enabled = can_revert(project);
        for (action, item) in &self.items {
            if *action == MenuAction::Revert {
                item.set_enabled(enabled);
            }
        }
    }
}

/// The native menu bar of [`MENU_BAR`], its Window and Help menus, its
/// items' chords the keymap's (`chords`); built on the main thread, as
/// `muda` requires.
pub(super) fn menu_bar(chords: &[(MenuAction, Option<String>)]) -> muda::Result<MenuBar> {
    let bar = Menu::new();
    let mut windows = None;
    let mut help = None;
    let mut own = Vec::new();
    for (name, items) in MENU_BAR {
        let built: Vec<Box<dyn IsMenuItem>> = items
            .iter()
            .map(|item| menu_item(*item, &mut own))
            .collect::<muda::Result<_>>()?;
        let refs: Vec<&dyn IsMenuItem> = built.iter().map(AsRef::as_ref).collect();
        let submenu = Submenu::with_items(name, true, &refs)?;
        bar.append(&submenu)?;
        if name == WINDOW_MENU {
            windows = Some(submenu);
        } else if name == HELP_MENU {
            help = Some(submenu);
        }
    }
    let menu = MenuBar {
        bar,
        windows,
        help,
        items: own,
    };
    menu.set_chords(chords);
    Ok(menu)
}

fn menu_item(
    item: MenuItem,
    own: &mut Vec<(MenuAction, muda::MenuItem)>,
) -> muda::Result<Box<dyn IsMenuItem>> {
    Ok(match item {
        MenuItem::Own(action, label) => {
            let made = muda::MenuItem::with_id(action.id(), label, true, None);
            own.push((action, made.clone()));
            Box::new(made)
        }
        MenuItem::About => Box::new(PredefinedMenuItem::about(
            None,
            Some(AboutMetadata {
                name: Some("Signal".to_owned()),
                version: Some(signal_app::VERSION.to_owned()),
                ..AboutMetadata::default()
            }),
        )),
        MenuItem::Hide => Box::new(PredefinedMenuItem::hide(None)),
        MenuItem::HideOthers => Box::new(PredefinedMenuItem::hide_others(None)),
        MenuItem::ShowAll => Box::new(PredefinedMenuItem::show_all(None)),
        MenuItem::Undo => Box::new(PredefinedMenuItem::undo(None)),
        MenuItem::Redo => Box::new(PredefinedMenuItem::redo(None)),
        MenuItem::Cut => Box::new(PredefinedMenuItem::cut(None)),
        MenuItem::Copy => Box::new(PredefinedMenuItem::copy(None)),
        MenuItem::Paste => Box::new(PredefinedMenuItem::paste(None)),
        MenuItem::SelectAll => Box::new(PredefinedMenuItem::select_all(None)),
        MenuItem::Minimize => Box::new(PredefinedMenuItem::minimize(None)),
        MenuItem::Zoom => Box::new(PredefinedMenuItem::zoom(None)),
        MenuItem::Fullscreen => Box::new(PredefinedMenuItem::fullscreen(None)),
        MenuItem::BringAllToFront => Box::new(PredefinedMenuItem::bring_all_to_front(None)),
        MenuItem::Separator => Box::new(PredefinedMenuItem::separator()),
    })
}
