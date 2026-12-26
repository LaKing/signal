use std::path::{Path, PathBuf};

use signal_ui::ProjectStatus;
use signal_ui::keys::Keys;

use super::{
    ExitPlan, MENU_BAR, MenuAction, MenuItem, PANEL_WINDOW_PAGE, Prompt, QUIT, QuitRoute,
    REVERT_BUTTONS, REVERT_INFORMATIVE, RevertPlan, RevertPrompt, answer, asks, can_revert,
    default_save_name, dropped, exit_plan, may_navigate, menu_chords, origin_of, page_url,
    panel_page_url, prompt_buttons, prompt_informative, prompt_text, revert_plan, revert_text,
    save_target, settings_path, title, view_path, view_title, window_of, window_title,
    with_signal_extension,
};
use crate::layout::WindowView;
use crate::setup::Window;

/// The items of `menu` and their chords in the built-in keymap.
fn own(menu: &str) -> Vec<(&'static str, Option<String>)> {
    let chords = menu_chords(&Keys::built_in(Path::new("keys.toml")));
    MENU_BAR
        .iter()
        .find(|(name, _)| *name == menu)
        .unwrap()
        .1
        .iter()
        .filter_map(|item| match item {
            MenuItem::Own(action, label) => {
                let chord = chords.iter().find(|(a, _)| a == action).unwrap().1.clone();
                Some((*label, chord))
            }
            _ => None,
        })
        .collect()
}

fn chord(text: &str) -> Option<String> {
    Some(text.to_owned())
}

/// M2.8-11 AC12, AC15: the app menu, File and Edit (and Window, ADR
/// 0032; Project, ADR 0033, with Restart from Files, handed to the
/// page, which sends `transport.play`; Settings… and Help, ADR 0034).
/// The chords are the keymap's (`ui/lib/keys.default.js`).
#[test]
fn the_menu_bar_has_the_app_menu_file_and_edit() {
    let names: Vec<&str> = MENU_BAR.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names,
        ["Signal", "File", "Edit", "Project", "Window", "Help"]
    );
    assert_eq!(
        own("File"),
        [
            ("Open…", chord("Cmd+O")),
            ("Open Included Project…", None),
            ("Save", chord("Cmd+S")),
            ("Save As…", chord("Shift+Cmd+S")),
            ("Revert to Saved…", None),
            ("Interfaces Config…", chord("Alt+Cmd+,")),
            ("Quit", chord("Cmd+Q"))
        ]
    );
    assert_eq!(
        own("Signal"),
        [
            ("Settings…", chord("Cmd+,")),
            ("Quit Signal", chord("Cmd+Q"))
        ]
    );
    assert_eq!(own("Project"), [("Restart from Files", None)]);
    assert_eq!(own("Help"), [("Keyboard Shortcuts", chord("Cmd+/"))]);
    assert_eq!(
        MenuAction::Restart.page_script().unwrap(),
        "window.dispatchEvent(new CustomEvent('signal-menu', { detail: \"restart\" }))"
    );
    let (_, app) = MENU_BAR[0];
    for item in [MenuItem::About, MenuItem::Hide, QUIT] {
        assert!(app.contains(&item), "{item:?}");
    }
    let (_, edit) = MENU_BAR[2];
    let edit: Vec<MenuItem> = edit
        .iter()
        .copied()
        .filter(|i| *i != MenuItem::Separator)
        .collect();
    assert_eq!(
        edit,
        [
            MenuItem::Undo,
            MenuItem::Redo,
            MenuItem::Cut,
            MenuItem::Copy,
            MenuItem::Paste,
            MenuItem::SelectAll
        ]
    );
}

/// ADR 0032: the Window menu opens main, schematic and panel windows,
/// resets the layout, and has the system's window items; no chord is
/// taken twice (ADR 0034: the keymap's conflicts).
#[test]
fn the_window_menu_opens_more_windows() {
    let (_, window) = MENU_BAR[4];
    assert_eq!(
        window,
        [
            MenuItem::Own(MenuAction::NewMain, "New Main Window"),
            MenuItem::Own(MenuAction::NewSchematic, "New Schematic Window"),
            MenuItem::Own(MenuAction::NewPanel, "New Panel Window"),
            MenuItem::Separator,
            MenuItem::Own(MenuAction::ResetLayout, "Reset Layout"),
            MenuItem::Separator,
            MenuItem::Minimize,
            MenuItem::Zoom,
            MenuItem::Fullscreen,
            MenuItem::Separator,
            MenuItem::BringAllToFront,
        ]
    );
    assert_eq!(own("Window")[0], ("New Main Window", chord("Shift+Cmd+N")));
    let chords = menu_chords(&Keys::built_in(Path::new("keys.toml")));
    let mut taken: Vec<String> = chords.iter().filter_map(|(_, c)| c.clone()).collect();
    let all = taken.len();
    taken.sort_unstable();
    taken.dedup();
    assert_eq!(taken.len(), all, "a chord taken twice: {taken:?}");
    // Minimize ⌘M, Hide ⌘H, full screen ⌃⌘F, the Edit menu's: none of
    // Signal's own.
    for system in [
        "Cmd+M",
        "Cmd+H",
        "Cmd+Z",
        "Cmd+X",
        "Cmd+C",
        "Cmd+V",
        "Cmd+A",
        "Ctrl+Cmd+F",
    ] {
        assert!(!taken.iter().any(|c| c == system), "{system}");
    }
    for action in [
        MenuAction::NewMain,
        MenuAction::NewSchematic,
        MenuAction::NewPanel,
        MenuAction::ResetLayout,
        MenuAction::Settings,
        MenuAction::KeysHelp,
    ] {
        assert_eq!(action.page_script(), None, "{action:?}: the app does it");
        assert_eq!(MenuAction::of(action.id()), Some(action));
    }
}

/// ADR 0034: every menu action is a menu command of the keymap, and
/// every menu command is one of the menu's actions; a chord from
/// `keys.toml` is the item's.
#[test]
fn the_menu_s_chords_are_the_keymap_s() {
    let defaults = signal_ui::keys::defaults();
    let menu: Vec<&str> = defaults
        .commands
        .iter()
        .filter(|c| c.menu)
        .map(|c| c.id.as_str())
        .collect();
    for action in MenuAction::ALL {
        assert!(menu.contains(&action.command()), "{action:?}");
        assert_eq!(MenuAction::of_command(action.command()), Some(action));
    }
    assert_eq!(menu.len(), MenuAction::ALL.len());
    assert_eq!(MenuAction::of_command("view.page_down"), None);
    let keys = Keys::parse(
        "[window]\nnew_schematic = [\"Shift+Cmd+N\", \"F5\"]\nnew_main = []\n",
        Path::new("keys.toml"),
    );
    let chords = menu_chords(&keys);
    let of = |action| chords.iter().find(|(a, _)| *a == action).unwrap().1.clone();
    assert_eq!(of(MenuAction::NewSchematic), chord("Shift+Cmd+N"));
    assert_eq!(of(MenuAction::NewMain), None);
    assert_eq!(settings_path(true), "/ui/app/settings.html?view=reference");
}

/// ADR 0032: every view is a page of the same server, with the same
/// fragment, so each window is one more client; titles say the view.
#[test]
fn each_view_is_a_page_of_the_app_s_server() {
    let app = "http://127.0.0.1:5123/ui/app/index.html#ws=5124&token=ab";
    let url = |view| page_url(app, view_path(view));
    assert_eq!(url(WindowView::Main), app);
    assert_eq!(
        url(WindowView::Schematic),
        "http://127.0.0.1:5123/schematic#ws=5124&token=ab"
    );
    assert_eq!(
        url(WindowView::Panel),
        "http://127.0.0.1:5123/ui/app/panel-window.html#ws=5124&token=ab"
    );
    for view in [WindowView::Main, WindowView::Schematic, WindowView::Panel] {
        assert!(may_navigate(&url(view), origin_of(app)));
    }
    // ADR 0053: a panel window holds the project's panel token, never
    // the session's.
    assert_eq!(
        panel_page_url(app, PANEL_WINDOW_PAGE, Some("cd")),
        "http://127.0.0.1:5123/ui/app/panel-window.html#ws=5124&token=cd"
    );
    assert_eq!(
        panel_page_url(app, PANEL_WINDOW_PAGE, None),
        "http://127.0.0.1:5123/ui/app/panel-window.html#ws=5124"
    );
    let kick = status(Some("/p/kick.signal"), "kick", true);
    assert_eq!(
        view_title(WindowView::Main, Some(&kick)),
        "kick.signal — Edited"
    );
    assert_eq!(
        view_title(WindowView::Schematic, Some(&kick)),
        "Signal — Schematic — kick.signal — Edited"
    );
    assert_eq!(
        view_title(WindowView::Panel, Some(&kick)),
        "Signal — Panel — kick.signal — Edited"
    );
    assert_eq!(view_title(WindowView::Panel, None), "Signal — Panel");
    assert_eq!(view_title(WindowView::Main, None), "Signal");
    assert_eq!(
        window_title(WindowView::Panel, "Panel window 2 (screen 3)", Some(&kick)),
        "Signal — Panel window 2 — kick.signal — Edited"
    );
    assert_eq!(
        window_title(WindowView::Main, "Main window 2", None),
        "Signal",
        "a main window's is the project's"
    );
}

#[test]
fn each_own_item_has_its_action_and_the_page_gets_all_but_quit() {
    for (_, items) in MENU_BAR {
        for item in items {
            if let MenuItem::Own(action, _) = item {
                assert_eq!(MenuAction::of(action.id()), Some(*action));
            }
        }
    }
    assert_eq!(MenuAction::of("rm -rf"), None);
    assert_eq!(
        MenuAction::Open.page_script().unwrap(),
        "window.dispatchEvent(new CustomEvent('signal-menu', { detail: \"open\" }))"
    );
    assert!(MenuAction::Save.page_script().unwrap().contains("\"save\""));
    assert!(
        MenuAction::Setup
            .page_script()
            .unwrap()
            .contains("\"setup\"")
    );
    assert_eq!(MenuAction::Quit.page_script(), None, "the window quits");
    assert_eq!(
        MenuAction::SaveAs.page_script(),
        None,
        "the window's save panel"
    );
    assert_eq!(
        MenuAction::Revert.page_script(),
        None,
        "the window's prompt"
    );
}

#[test]
fn only_the_app_s_server_is_navigated_to() {
    let url = "http://127.0.0.1:5123/ui/app/index.html#ws=5124&token=ab";
    let origin = origin_of(url);
    assert_eq!(origin, "http://127.0.0.1:5123");
    assert!(may_navigate(url, origin));
    assert!(may_navigate(
        "http://127.0.0.1:5123/project/main.html#ws=1",
        origin
    ));
    assert!(!may_navigate("http://127.0.0.1:51234/", origin));
    assert!(!may_navigate("http://127.0.0.1:5123.evil.example/", origin));
    assert!(!may_navigate("https://example.com/", origin));
}

#[test]
fn only_a_dropped_folder_is_opened() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert_eq!(dropped(dir), Ok(dir));
    assert_eq!(
        dropped(&dir.join("Cargo.toml")),
        Err("open a project folder, its project.toml or a .signal file")
    );
    let kick = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../projects/kick"));
    assert_eq!(dropped(&kick.join("project.toml")), Ok(kick), "its folder");
    assert!(dropped(&dir.join("project.toml")).is_err(), "no such file");
}

/// M2.8-12 AC13: a .signal file is opened as one; a missing one is not.
#[test]
fn a_dropped_signal_file_is_opened() {
    let base = std::env::temp_dir().join(format!("signal-window-drop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let file = base.join("kick.signal");
    std::fs::write(&file, "zip").unwrap();
    assert_eq!(dropped(&file), Ok(file.as_path()));
    assert!(dropped(&base.join("gone.signal")).is_err());
    std::fs::remove_dir_all(&base).unwrap();
}

fn status(file: Option<&str>, name: &str, edited: bool) -> ProjectStatus {
    ProjectStatus {
        dir: PathBuf::from("/open/kick-1-1"),
        file: file.map(PathBuf::from),
        name: name.to_owned(),
        edited,
        unsaved: 0,
    }
}

/// M2.8-12 AC17, AC19: the title says "— Edited"; Save As offers
/// <project name>.signal and always writes a .signal file.
#[test]
fn the_title_and_save_as_name_follow_the_project() {
    assert_eq!(title(None), "Signal");
    let file = status(Some("/p/kick.signal"), "kick", false);
    assert_eq!(title(Some(&file)), "kick.signal");
    let edited = status(Some("/p/kick.signal"), "kick", true);
    assert_eq!(title(Some(&edited)), "kick.signal — Edited");
    let folder = status(None, "pulse", false);
    assert_eq!(title(Some(&folder)), "pulse");
    assert_eq!(default_save_name(Some(&folder)), "pulse.signal");
    assert_eq!(default_save_name(Some(&file)), "kick.signal");
    assert_eq!(default_save_name(None), "Untitled.signal");
    assert_eq!(
        with_signal_extension(PathBuf::from("/p/kick")),
        PathBuf::from("/p/kick.signal")
    );
    assert_eq!(
        with_signal_extension(PathBuf::from("/p/kick.signal")),
        PathBuf::from("/p/kick.signal")
    );
    assert_eq!(
        with_signal_extension(PathBuf::from("/p/kick.v2")),
        PathBuf::from("/p/kick.v2.signal")
    );
}

/// Second-opinion review of M2.8-12: typing `kick` must not replace an
/// existing `kick.signal` the panel never asked about.
#[test]
fn save_as_never_replaces_a_file_the_panel_did_not_ask_about() {
    let dir = std::env::temp_dir().join(format!("signal-save-target-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let existing = dir.join("kick.signal");
    std::fs::write(&existing, b"x").unwrap();
    assert!(
        save_target(dir.join("kick"))
            .unwrap_err()
            .contains("kick.signal already exists")
    );
    assert_eq!(
        save_target(existing.clone()),
        Ok(existing),
        "chosen itself: the panel asked"
    );
    assert_eq!(save_target(dir.join("pulse")), Ok(dir.join("pulse.signal")));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// M2.8-12 AC20 and operator decision operator-request:009: the close
/// button, the menu's Quit and opening another project offer Save, Don't
/// Save and Cancel; the Dock's Quit and logout offer Save and Don't Save,
/// and an unanswered prompt keeps the edits.
#[test]
fn the_prompt_offers_cancel_wherever_it_can() {
    assert_eq!(prompt_text("kick"), "Save changes to kick?");
    assert!(!prompt_informative(0).contains("value"));
    assert!(prompt_informative(2).contains("2 values you set are"));
    for route in [QuitRoute::Window, QuitRoute::Menu, QuitRoute::Open] {
        assert_eq!(
            prompt_buttons(route),
            [Prompt::Save, Prompt::Cancel, Prompt::DontSave],
            "{route:?}"
        );
        assert_eq!(Prompt::of(route, 1), Some(Prompt::Cancel));
        assert_eq!(Prompt::of(route, 2), Some(Prompt::DontSave));
    }
    assert_eq!(
        prompt_buttons(QuitRoute::Terminate),
        [Prompt::Save, Prompt::DontSave]
    );
    assert_eq!(Prompt::of(QuitRoute::Terminate, 1), Some(Prompt::DontSave));
    assert_eq!(Prompt::of(QuitRoute::Terminate, 2), None);
    let labels: Vec<&str> = prompt_buttons(QuitRoute::Menu)
        .iter()
        .map(|p| p.label())
        .collect();
    assert_eq!(labels, ["Save", "Cancel", "Don't Save"]);

    assert_eq!(exit_plan(false, None), ExitPlan::Go);
    assert_eq!(exit_plan(false, Some(Prompt::Cancel)), ExitPlan::Go);
    assert_eq!(exit_plan(true, Some(Prompt::Save)), ExitPlan::Save);
    assert_eq!(exit_plan(true, Some(Prompt::Cancel)), ExitPlan::Stay);
    assert_eq!(exit_plan(true, Some(Prompt::DontSave)), ExitPlan::Discard);
    assert_eq!(exit_plan(true, None), ExitPlan::Keep);
    let terminate = |i| exit_plan(true, Prompt::of(QuitRoute::Terminate, i));
    assert_eq!(terminate(0), ExitPlan::Save);
    assert_eq!(terminate(1), ExitPlan::Discard);
    assert_eq!(terminate(2), ExitPlan::Keep, "no Cancel when terminating");
}

/// The owner's request of 2026-10-29: `./start.sh`'s restart asks
/// nothing and keeps an edited project's working folder (as an
/// unanswered prompt does); every other route still asks.
#[test]
fn a_developer_restart_asks_nothing_and_keeps_the_edits() {
    assert!(prompt_buttons(QuitRoute::Restart).is_empty());
    assert_eq!(Prompt::of(QuitRoute::Restart, 0), None);
    assert!(!asks(QuitRoute::Restart));
    let never = || -> Option<Prompt> { panic!("a restart runs no prompt") };
    assert_eq!(answer(QuitRoute::Restart, true, never), None);
    assert_eq!(
        exit_plan(true, answer(QuitRoute::Restart, true, never)),
        ExitPlan::Keep
    );
    assert_eq!(
        exit_plan(false, answer(QuitRoute::Restart, false, never)),
        ExitPlan::Go
    );

    for route in [
        QuitRoute::Window,
        QuitRoute::Menu,
        QuitRoute::Open,
        QuitRoute::Terminate,
    ] {
        assert!(asks(route), "{route:?}");
        assert_eq!(
            answer(route, true, || Some(Prompt::Save)),
            Some(Prompt::Save),
            "{route:?}"
        );
        assert_eq!(answer(route, false, never), None, "not edited: {route:?}");
    }
}

/// The owner's request of 2026-10-25 ("jó lenne egy file revert is"):
/// Revert to Saved… is enabled for a `.signal` project with changes
/// (edited, or unsaved live values), never for a folder project; it
/// asks with Cancel (the default) and Revert, and only Revert lets the
/// changes go.
#[test]
fn revert_asks_first_and_only_for_a_changed_signal_file() {
    let saved = status(Some("/p/kick.signal"), "kick", false);
    let edited = status(Some("/p/kick.signal"), "kick", true);
    let live = ProjectStatus {
        unsaved: 2,
        ..saved.clone()
    };
    let folder = ProjectStatus {
        unsaved: 3,
        ..status(None, "pulse", true)
    };
    assert!(!can_revert(None));
    assert!(!can_revert(Some(&saved)), "nothing to go back from");
    assert!(can_revert(Some(&edited)));
    assert!(can_revert(Some(&live)), "unsaved live values");
    assert!(!can_revert(Some(&folder)), "a folder has no saved version");

    assert_eq!(
        revert_text("kick"),
        "Revert to the last saved version of kick?"
    );
    assert_eq!(REVERT_INFORMATIVE, "Your changes since then are lost.");
    let labels: Vec<&str> = REVERT_BUTTONS.iter().map(|b| b.label()).collect();
    assert_eq!(labels, ["Cancel", "Revert"], "Cancel first");
    assert_eq!(RevertPrompt::of(0), Some(RevertPrompt::Cancel));
    assert_eq!(RevertPrompt::of(1), Some(RevertPrompt::Revert));
    assert_eq!(RevertPrompt::of(2), None);
    assert_eq!(RevertPrompt::Cancel.key_equivalent(), "\u{1b}", "Escape");
    assert!(RevertPrompt::Revert.destructive());
    assert!(!RevertPrompt::Cancel.destructive());
    assert_eq!(
        RevertPrompt::Revert.key_equivalent(),
        "",
        "no key reverts: never Return"
    );

    let edited = Some(&edited);
    assert_eq!(revert_plan(edited, RevertPrompt::of(1)), RevertPlan::Revert);
    assert_eq!(revert_plan(edited, RevertPrompt::of(0)), RevertPlan::Stay);
    assert_eq!(revert_plan(edited, None), RevertPlan::Stay, "unanswered");
    assert_eq!(
        revert_plan(Some(&live), Some(RevertPrompt::Revert)),
        RevertPlan::Revert
    );
    for nothing in [None, Some(&saved), Some(&folder)] {
        assert_eq!(
            revert_plan(nothing, Some(RevertPrompt::Revert)),
            RevertPlan::Nothing,
            "{nothing:?}"
        );
    }
}

#[test]
fn a_window_size_is_recorded_in_points() {
    assert_eq!(
        window_of(900.0, 600.5),
        Some(Window {
            width: 900.0,
            height: 600.5
        })
    );
    assert_eq!(window_of(0.0, 600.0), None);
    assert_eq!(window_of(f64::NAN, 600.0), None);
}
