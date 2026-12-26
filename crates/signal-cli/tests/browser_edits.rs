//! The plane's edits made by hand in a headless Chrome, each with its way
//! back (`scripts/browser-edits.mjs`), on a copy of `projects/studio-poly`
//! and the null driver. Without `node` or Chrome it fails where `CI` is set
//! (the hosted macOS runners have both) and is skipped elsewhere, with a
//! `SKIPPED` line written past the test harness's capture.

use std::io::Write;
use std::path::Path;
use std::process::Command;

const CHROME: &str = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";

#[test]
fn every_edit_in_a_browser_has_its_way_back() {
    let chrome = std::env::var("CHROME").unwrap_or_else(|_| CHROME.to_owned());
    let missing = if Command::new("node").arg("--version").output().is_err() {
        Some("node is not on PATH".to_owned())
    } else if !Path::new(&chrome).exists() {
        Some(format!("{chrome} is not installed"))
    } else {
        None
    };
    if let Some(missing) = missing {
        let in_ci = std::env::var("CI").is_ok_and(|v| !matches!(v.as_str(), "" | "0" | "false"));
        assert!(!in_ci, "the browser edits: {missing}, and CI is set");
        let _ = writeln!(
            std::io::stderr(),
            "SKIPPED the browser edits: {missing} (outside CI only)"
        );
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = Command::new("node")
        .arg("scripts/browser-edits.mjs")
        .arg(env!("CARGO_BIN_EXE_signal"))
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
