//! Alerts and file panels.

use std::path::PathBuf;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAlert, NSAlertFirstButtonReturn, NSApplication, NSModalResponse, NSModalResponseOK,
    NSOpenPanel, NSSavePanel, NSWindow,
};
use objc2_foundation::NSString;
use signal_app::window::{
    Prompt, QuitRoute, RESET_BUTTONS, RESET_INFORMATIVE, RESET_TEXT, REVERT_BUTTONS,
    REVERT_INFORMATIVE, prompt_buttons, prompt_informative, prompt_text, revert_text,
};

use super::{Asked, Choice, Proxy, UserEvent};

/// "Open which project does <name> include?" as a native alert, a button
/// per include (`<key> — <folder or file>`) and Cancel; None off the main
/// thread.
pub(super) fn include_alert(
    name: &str,
    includes: &[(String, PathBuf)],
) -> Option<Retained<NSAlert>> {
    let mtm = MainThreadMarker::new()?;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&format!(
        "Open which project does {name} include?"
    )));
    alert.setInformativeText(&NSString::from_str(&format!(
        "It opens in place of {name}."
    )));
    for (key, path) in includes {
        let shown = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        alert.addButtonWithTitle(&NSString::from_str(&format!("{key} — {shown}")));
    }
    alert.addButtonWithTitle(&NSString::from_str("Cancel"));
    Some(alert)
}

/// "Revert to the last saved version of <name>?" as a native alert (as
/// the "Save changes?" prompt) with Cancel first and Revert, each given its
/// key equivalent explicitly (Escape on Cancel, none on Revert:
/// `RevertPrompt::key_equivalent`), Revert marked destructive; None off the
/// main thread.
pub(super) fn revert_alert(name: &str) -> Option<Retained<NSAlert>> {
    let mtm = MainThreadMarker::new()?;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&revert_text(name)));
    alert.setInformativeText(&NSString::from_str(REVERT_INFORMATIVE));
    for button in REVERT_BUTTONS {
        let added = alert.addButtonWithTitle(&NSString::from_str(button.label()));
        added.setKeyEquivalent(&NSString::from_str(button.key_equivalent()));
        added.setHasDestructiveAction(button.destructive());
    }
    Some(alert)
}

/// "Reset the window layout?" as a native alert, Cancel (Escape) first and
/// Reset marked destructive without a key; None off the main thread.
pub(super) fn reset_alert() -> Option<Retained<NSAlert>> {
    let mtm = MainThreadMarker::new()?;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(RESET_TEXT));
    alert.setInformativeText(&NSString::from_str(RESET_INFORMATIVE));
    for (i, label) in RESET_BUTTONS.iter().enumerate() {
        let added = alert.addButtonWithTitle(&NSString::from_str(label));
        added.setKeyEquivalent(&NSString::from_str(if i == 0 { "\u{1b}" } else { "" }));
        added.setHasDestructiveAction(i == 1);
    }
    Some(alert)
}

/// "Save changes to <name>?" run modally (terminating only: see
/// [`closing`]); the answer, or None when it cannot run.
pub(super) fn ask(route: QuitRoute, name: &str, unwritten: usize) -> Option<Prompt> {
    let index = save_alert(route, name, unwritten)?
        .runModal()
        .checked_sub(NSAlertFirstButtonReturn)?;
    Prompt::of(route, usize::try_from(index).ok()?)
}

/// A sheet's answer to "Save changes?" on `route`: anything but a button of
/// the prompt (the sheet closed otherwise) stays, as Cancel does.
pub(super) fn sheet_answer(route: QuitRoute, index: Option<usize>) -> Option<Prompt> {
    Some(
        index
            .and_then(|i| Prompt::of(route, i))
            .unwrap_or(Prompt::Cancel),
    )
}

/// "Save changes to <name>?" as a native alert (NSAlert, safe API) with the
/// buttons of `route`, saying how many values set live its files do not
/// hold; None off the main thread.
pub(super) fn save_alert(
    route: QuitRoute,
    name: &str,
    unwritten: usize,
) -> Option<Retained<NSAlert>> {
    let mtm = MainThreadMarker::new()?;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&prompt_text(name)));
    alert.setInformativeText(&NSString::from_str(&prompt_informative(unwritten)));
    for prompt in prompt_buttons(route) {
        alert.addButtonWithTitle(&NSString::from_str(prompt.label()));
    }
    Some(alert)
}

/// "Signal's engine stopped" as a native alert with Quit and Not Now; None
/// off the main thread.
pub(super) fn stopped_alert(why: &str) -> Option<Retained<NSAlert>> {
    let mtm = MainThreadMarker::new()?;
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str("Signal's engine stopped"));
    alert.setInformativeText(&NSString::from_str(&format!(
        "An internal error ended it: {why}. The project's edits are kept: quit, start Signal and open the project again."
    )));
    alert.addButtonWithTitle(&NSString::from_str("Quit"));
    alert.addButtonWithTitle(&NSString::from_str("Not Now"));
    Some(alert)
}

/// Shows `alert` as a sheet on the key (or main) window and returns at
/// once; when it closes, `proxy` is sent [`UserEvent::Answered`] with
/// `asked` and the button's index. A modal alert (`runModal`) would run
/// inside tao's event handler, where a quit asked meanwhile waits for
/// itself forever (as [`begin_panel`]). The key or main window, else
/// (Signal in the background: neither) its first visible window; with none
/// at all it runs modally after all. `about` is the project folder asked
/// about, sent back with the answer. Returns the window it is attached to.
pub(super) fn begin_alert(
    alert: &NSAlert,
    mtm: MainThreadMarker,
    proxy: &Proxy,
    asked: Asked,
    about: Option<PathBuf>,
) -> Option<Retained<NSWindow>> {
    let proxy = proxy.clone();
    let asked = std::cell::Cell::new(Some(asked));
    let about = std::cell::Cell::new(about);
    let answered = move |response: NSModalResponse| {
        let Some(asked) = asked.take() else {
            return;
        };
        let index = response
            .checked_sub(NSAlertFirstButtonReturn)
            .and_then(|i| usize::try_from(i).ok());
        let _ = proxy.send_event(UserEvent::Answered(asked, index, about.take()));
    };
    let app = NSApplication::sharedApplication(mtm);
    let visible = || {
        let all = app.windows();
        (0..all.count())
            .map(|i| all.objectAtIndex(i))
            .find(|w| w.isVisible())
    };
    match app
        .keyWindow()
        .or_else(|| app.mainWindow())
        .or_else(visible)
    {
        Some(window) => {
            let handler = RcBlock::new(answered);
            alert.beginSheetModalForWindow_completionHandler(&window, Some(&handler));
            Some(window)
        }
        None => {
            answered(alert.runModal());
            None
        }
    }
}

/// Shows `panel` modeless and returns at once; when it closes, `proxy` is
/// sent [`UserEvent::Chosen`] with `choice` and the path chosen (None when
/// cancelled). A modal panel (`runModal`) would run inside tao's event
/// handler, and a quit asked meanwhile (`./start.sh`, a logout) re-enters
/// that handler from the panel's loop and waits for itself forever.
fn begin_panel(panel: Retained<NSSavePanel>, proxy: &Proxy, choice: Choice) {
    let shown = panel.clone();
    let proxy = proxy.clone();
    let choice = std::cell::Cell::new(Some(choice));
    let handler = RcBlock::new(move |response: NSModalResponse| {
        let Some(choice) = choice.take() else {
            return;
        };
        let path = (response == NSModalResponseOK)
            .then(|| shown.URL().and_then(|url| url.path()))
            .flatten()
            .map(|path| PathBuf::from(path.to_string()));
        let _ = proxy.send_event(UserEvent::Chosen(choice, path));
    });
    panel.beginWithCompletionHandler(&handler);
}

/// The system's chooser for a project (NSOpenPanel, modeless): a folder, a
/// project's `project.toml` (which opens its folder) or a `.signal` file,
/// on the main thread; the choice comes back as [`UserEvent::Chosen`].
pub(super) fn choose_project(proxy: &Proxy, choice: Choice) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(true);
    panel.setAllowsMultipleSelection(false);
    panel.setPrompt(Some(&NSString::from_str("Open")));
    panel.setMessage(Some(&NSString::from_str(
        "Choose a project folder, its project.toml, or a .signal file",
    )));
    begin_panel(Retained::into_super(panel), proxy, choice);
}

/// The system's save panel (NSSavePanel, modeless) named `name`, for Save
/// As…; the file comes back as [`UserEvent::Chosen`].
pub(super) fn choose_save(name: &str, proxy: &Proxy) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let panel = NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&NSString::from_str(name));
    panel.setCanCreateDirectories(true);
    panel.setPrompt(Some(&NSString::from_str("Save")));
    panel.setMessage(Some(&NSString::from_str(
        "Save the project as one .signal file",
    )));
    begin_panel(panel, proxy, Choice::SaveAs);
}

/// The system's save panel for a new project folder named `name` (ADR
/// 0051 §10: an instrument saved as a project); the path comes back as
/// [`UserEvent::Chosen`].
pub(super) fn choose_folder_to_save(name: &str, proxy: &Proxy, choice: Choice) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let panel = NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&NSString::from_str(name));
    panel.setCanCreateDirectories(true);
    panel.setPrompt(Some(&NSString::from_str("Save")));
    panel.setMessage(Some(&NSString::from_str(
        "Save the instrument as a project folder",
    )));
    begin_panel(panel, proxy, choice);
}
