use super::{Args, sheet_answer};
use clap::Parser;
use signal_app::window::{Prompt, QuitRoute};
use std::path::PathBuf;

#[test]
fn a_sheet_closed_without_a_button_stays() {
    let menu = |index| sheet_answer(QuitRoute::Menu, index);
    assert_eq!(menu(Some(0)), Some(Prompt::Save));
    assert_eq!(menu(Some(1)), Some(Prompt::Cancel));
    assert_eq!(menu(Some(2)), Some(Prompt::DontSave));
    assert_eq!(menu(Some(3)), Some(Prompt::Cancel));
    assert_eq!(menu(None), Some(Prompt::Cancel));
}

#[test]
fn setup_and_project_flags() {
    let args = Args::try_parse_from([
        "signal-app",
        "--setup",
        "s.toml",
        "--project",
        "projects/kick",
    ])
    .unwrap();
    assert_eq!(
        args,
        Args {
            setup: Some(PathBuf::from("s.toml")),
            project: Some(PathBuf::from("projects/kick")),
        }
    );
    assert_eq!(
        Args::try_parse_from(["signal-app"]).unwrap(),
        Args {
            setup: None,
            project: None
        }
    );
}
