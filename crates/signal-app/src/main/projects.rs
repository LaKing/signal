//! The project opened, saved, reverted and closed.

use std::path::{Path, PathBuf};

use signal_app::layout::{default_layout, write_layout};
use signal_app::server::AppServer;
use signal_app::window::{
    ExitPlan, Prompt, QuitRoute, RevertPlan, RevertPrompt, answer, asks, can_revert, dropped,
    exit_plan, revert_plan, save_target,
};
use signal_ui::Edits;

use super::dialogs::{ask, include_alert, revert_alert, save_alert};
use super::windows::Windows;
use super::{Asked, Proxy, Target};

/// Before the app closes by `route`: an edited `.signal` project's prompt.
/// `None` stays (Cancel, a failed save, or the prompt shown as a sheet and
/// not yet `answered`); else whether the edits are let go (an unanswered
/// prompt keeps them in the working folder). Terminating asks modally: the
/// loop is ending, so a sheet's answer would never come back.
pub(super) fn closing(
    server: &AppServer,
    windows: &mut Windows,
    target: &Target,
    proxy: &Proxy,
    route: QuitRoute,
    answered: Option<Option<Prompt>>,
) -> Option<bool> {
    let project = server.project();
    let unwritten = server.unwritten();
    let edited = project.as_ref().is_some_and(|p| p.edited) || unwritten > 0;
    let answer = match (&project, answered) {
        (_, Some(answer)) => answer,
        (Some(project), None) if route == QuitRoute::Terminate => {
            answer(route, edited, || ask(route, &project.name, unwritten))
        }
        (Some(project), None) if edited && asks(route) => {
            let alert = save_alert(route, &project.name, unwritten);
            windows.ask(proxy, alert, Asked::Close(route));
            return None;
        }
        (_, None) => None,
    };
    match exit_plan(edited, answer) {
        ExitPlan::Go | ExitPlan::Keep => Some(false),
        ExitPlan::Discard => Some(true),
        ExitPlan::Stay => None,
        ExitPlan::Save => {
            match write_and_save(server) {
                Ok(()) => Some(false),
                // Terminating cannot stay: the working folder keeps the edits.
                Err(message) if route == QuitRoute::Terminate => {
                    eprintln!("signal-app: {message}");
                    Some(false)
                }
                Err(message) => {
                    windows.tell(target, proxy, "signal-app-error", &message);
                    None
                }
            }
        }
    }
}

/// The prompt's Save: the values set live and not in the files are written
/// first, then a `.signal` project's file.
fn write_and_save(server: &AppServer) -> Result<(), String> {
    server.write_unsaved()?;
    server.save()
}

/// Opens what was chosen, dropped or opened in the Finder: refused unless a
/// folder, `project.toml` or `.signal` file; an edited project is asked
/// about first. The layout's last change is written to the project it is
/// of first.
pub(super) fn open_project(
    server: &AppServer,
    windows: &mut Windows,
    target: &Target,
    proxy: &Proxy,
    path: &Path,
) {
    let target_path = match dropped(path) {
        Ok(target_path) => target_path,
        Err(refusal) => return windows.tell(target, proxy, "signal-app-error", refusal),
    };
    // Its answer is about the project open now (the review of 7a7e5ee).
    if windows.asking {
        let refusal = "answer the question Signal shows first";
        return windows.tell(target, proxy, "signal-app-error", refusal);
    }
    windows.save(server, true);
    match server.project() {
        Some(project) if project.edited || server.unwritten() > 0 => {
            let alert = save_alert(QuitRoute::Open, &project.name, server.unwritten());
            windows.ask(proxy, alert, Asked::Open(target_path.to_path_buf()));
        }
        _ => open_answered(server, windows, target, proxy, target_path, None),
    }
}

/// Opens `target_path` once an edited project's prompt is `answer`ed (None:
/// it was not edited when asked about); the project is looked at again,
/// as it may have been saved meanwhile.
pub(super) fn open_answered(
    server: &AppServer,
    windows: &mut Windows,
    target: &Target,
    proxy: &Proxy,
    target_path: &Path,
    answer: Option<Prompt>,
) {
    let unwritten = server.unwritten() > 0;
    if unwritten
        && answer == Some(Prompt::Save)
        && let Err(message) = server.write_unsaved()
    {
        return windows.tell(target, proxy, "signal-app-error", &message);
    }
    let edited = server.project().is_some_and(|p| p.edited);
    let edits = match (edited, answer) {
        (false, Some(Prompt::Cancel)) => return,
        (false, _) | (true, None) => Edits::Ask,
        (true, Some(answer)) => match exit_plan(true, Some(answer)) {
            ExitPlan::Save => Edits::Save,
            ExitPlan::Discard => Edits::Discard,
            // Cancel: nothing is opened.
            _ => return,
        },
    };
    if let Err(message) = server.open(target_path, edits) {
        windows.tell(target, proxy, "signal-app-error", &message);
    }
}

/// File ▸ Open Included Project… (ADR 0035 §12): the project the open
/// one includes (or loads into a slot) opens as Open… opens a choice (its
/// edits asked about first); with several, a native alert asks which.
/// Not yet in a new instance while this one plays the host (§12): it opens
/// here.
pub(super) fn open_included(
    server: &AppServer,
    windows: &mut Windows,
    target: &Target,
    proxy: &Proxy,
) {
    let Some(project) = server.project() else {
        return windows.tell(target, proxy, "signal-app-error", "No project is open");
    };
    let includes = signal_project::includes_to_open(&project.dir);
    let path = match includes.as_slice() {
        [] => {
            let message = format!("{} includes no other project", project.name);
            return windows.tell(target, proxy, "signal-app-error", &message);
        }
        [(_, path)] => path.clone(),
        several => {
            let paths = several.iter().map(|(_, path)| path.clone()).collect();
            let alert = include_alert(&project.name, several);
            return windows.ask(proxy, alert, Asked::Include(paths));
        }
    };
    open_project(server, windows, target, proxy, &path);
}

/// Revert to Saved…: asked first ("Revert to the last saved version of
/// <name>?", Cancel the default); Revert opens the `.signal` file again
/// through the server, as an open of it with its changes let go (a save
/// still running is waited for, both by the look at the project here and
/// by the open). Nothing is asked when there is nothing to revert, and the
/// layout's pending change is not written: the file's `ui/` comes back.
pub(super) fn revert(server: &AppServer, windows: &mut Windows, proxy: &Proxy) {
    if let Some(shown) = server.project()
        && can_revert(Some(&shown))
    {
        windows.ask(proxy, revert_alert(&shown.name), Asked::Revert);
    }
}

/// Reverts once the prompt is `answer`ed, if there is still something to
/// revert.
pub(super) fn revert_answered(
    server: &AppServer,
    windows: &mut Windows,
    target: &Target,
    proxy: &Proxy,
    answer: Option<RevertPrompt>,
) {
    if revert_plan(server.project().as_ref(), answer) == RevertPlan::Revert
        && let Err(message) = server.revert()
    {
        windows.tell(target, proxy, "signal-app-error", &message);
    }
}

/// Everything back on one main window on the main screen; the screen
/// configuration's entry in `ui/windows.toml` is removed.
pub(super) fn reset_layout(
    server: Option<&AppServer>,
    windows: &mut Windows,
    target: &Target,
    proxy: &Proxy,
) {
    let layout = default_layout(&windows.screens, windows.size);
    windows.apply(target, proxy, &layout);
    if let (Some(server), Some(dir)) = (server, windows.dir.clone()) {
        let key = windows.screens.key.clone();
        let edit = Box::new(move |text: &str| write_layout(text, &key, None));
        if let Err(message) = server.write_windows(&dir, edit) {
            eprintln!("signal-app: {message}");
        }
    }
}

/// Save As… to `file`, chosen in the system's save panel with `<project
/// name>.signal`; the project is that file from then on.
pub(super) fn save_as(
    server: &AppServer,
    windows: &mut Windows,
    target: &Target,
    proxy: &Proxy,
    file: PathBuf,
) {
    let file = match save_target(file) {
        Ok(file) => file,
        Err(message) => return windows.tell(target, proxy, "signal-app-error", &message),
    };
    windows.save(server, true);
    match server.save_as(&file) {
        Ok(()) => windows.tell(
            target,
            proxy,
            "signal-app-notice",
            &format!("saved as {}", file.display()),
        ),
        Err(message) => windows.tell(target, proxy, "signal-app-error", &message),
    }
}
