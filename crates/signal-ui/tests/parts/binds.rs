//! A part's binds checked, and what may not be dropped.

use std::fs;
use std::path::Path;

use serde_json::json;
use signal_core::Registry;
use signal_project::{Project, Severity};
use signal_ui::bindings::{Checked, check_project};

use super::{MAIN, bookkeeping_rig, part, patch, read, scratch, send_patch};

/// The review's: every interface edit that drops a name the part binds is
/// `in-use` (a template set here), unless its controls go too; a rename
/// onto a name the part binds already is refused (its undo could not part
/// the two).
#[test]
fn every_edit_dropping_a_bound_name_is_in_use() {
    let mut rig = bookkeeping_rig("parts-dropped");
    let (mut ws, _) = rig.client();
    let dir = rig.dir.clone();
    let spare = part(
        "spare",
        "spare",
        "      <signal-knob bind=\".level\" label=\"level\"></signal-knob>\n",
    );
    fs::write(dir.join("ui/parts/spare.html"), &spare).unwrap();
    let refused = send_patch(
        &mut rig,
        &mut ws,
        1,
        json!([{"op": "slot.interface", "slot": "spare", "template": "lib.voice"}]),
        "error",
    );
    assert_eq!(refused["code"], "in-use", "{refused}");
    assert!(
        refused["message"].as_str().unwrap().contains("level"),
        "{refused}"
    );
    assert_eq!(read(&dir, "ui/parts/spare.html").unwrap(), spare);
    let set = patch(
        &mut rig,
        &mut ws,
        3,
        json!([{"op": "slot.interface", "slot": "spare", "template": "lib.voice", "removeControls": true}]),
    );
    assert!(
        !read(&dir, "ui/parts/spare.html")
            .unwrap()
            .contains(".level")
    );
    patch(&mut rig, &mut ws, 5, set["inverse"].clone());
    assert_eq!(read(&dir, "ui/parts/spare.html").unwrap(), spare);

    // A rename and its undo give the part back byte for byte; a rename onto
    // a name the part already binds (`.gain`, not in the interface) is refused.
    let fx = read(&dir, "ui/parts/fx.html").unwrap();
    let renamed = patch(
        &mut rig,
        &mut ws,
        7,
        json!([{"op": "slot.interface", "slot": "fx", "rename": {"volume": "w"}}]),
    );
    patch(&mut rig, &mut ws, 9, renamed["inverse"].clone());
    assert_eq!(read(&dir, "ui/parts/fx.html").unwrap(), fx);
    fs::write(
        dir.join("ui/parts/fx.html"),
        fx.replace(
            "bind=\".volume\"",
            "bind=\".volume\"></signal-knob>\n      <signal-knob bind=\".gain\"",
        ),
    )
    .unwrap();
    let refused = send_patch(
        &mut rig,
        &mut ws,
        11,
        json!([{"op": "slot.interface", "slot": "fx", "rename": {"volume": "gain"}}]),
        "error",
    );
    assert_eq!(refused["code"], "bad-value", "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .unwrap()
            .contains(".gain already"),
        "{refused}"
    );
    rig.finish();
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    signal_std::register(&mut registry).unwrap();
    registry
}

pub(super) fn checked(dir: &Path) -> Vec<Checked> {
    let project = Project::load(dir).unwrap();
    check_project(dir, &project, &registry()).unwrap()
}

pub(super) fn findings(all: &[Checked], file: &str) -> Vec<(Severity, String)> {
    all.iter()
        .find(|c| c.file == file)
        .unwrap_or_else(|| panic!("{file} not checked: {all:?}"))
        .findings
        .iter()
        .map(|f| (f.diagnostic.severity, f.diagnostic.message.clone()))
        .collect()
}

#[test]
fn a_parts_binds_are_checked_inside_its_slot() {
    let dir = scratch("check");
    // The loaded slot's part: its interface's ports and parameter.
    let all = checked(&dir);
    assert_eq!(findings(&all, "ui/main.html"), vec![]);
    let fx = findings(&all, "ui/parts/fx.html");
    // `.z` is an auto output nothing matches: inactive, not an error.
    assert_eq!(fx.len(), 1, "{fx:?}");
    assert_eq!(fx[0].0, Severity::Warning);
    assert!(fx[0].1.contains("inactive: /fx.z"), "{fx:?}");

    // Inside the content: active when it is there, inactive when not;
    // outside the interface or the slot: errors.
    let controls = "      <signal-value bind=\"/gain.db\"></signal-value>\n      <signal-knob bind=\".nothere\"></signal-knob>\n      <signal-scope bind=\"osc.out\"></signal-scope>\n      <signal-scope bind=\"../osc.out\"></signal-scope>\n";
    fs::write(dir.join("ui/parts/fx.html"), part("fx", "fx", controls)).unwrap();
    let fx = findings(&checked(&dir), "ui/parts/fx.html");
    assert_eq!(fx[0].0, Severity::Warning, "{fx:?}");
    assert!(
        fx[0]
            .1
            .contains("inactive: /fx/gain.db: not in /fx's current content"),
        "{fx:?}"
    );
    assert_eq!(fx[1].0, Severity::Error);
    assert!(
        fx[1].1.contains("not in fx's interface: `.nothere`"),
        "{fx:?}"
    );
    for f in &fx[2..] {
        assert_eq!(f.0, Severity::Error);
        assert!(f.1.contains("bind it from the host's panel"), "{fx:?}");
    }
    assert_eq!(fx.len(), 4);

    // The empty slot: its interface binds inactive.
    let controls = "      <signal-knob bind=\".level\"></signal-knob>\n      <signal-scope bind=\".b\"></signal-scope>\n";
    fs::write(
        dir.join("ui/parts/spare.html"),
        part("spare", "spare", controls),
    )
    .unwrap();
    let spare = findings(&checked(&dir), "ui/parts/spare.html");
    assert_eq!(spare.len(), 2, "{spare:?}");
    assert!(
        spare
            .iter()
            .all(|f| f.0 == Severity::Warning && f.1.contains("inactive")),
        "{spare:?}"
    );

    // The marker against the file's name.
    fs::write(dir.join("ui/parts/spare.html"), part("spare", "fx", "")).unwrap();
    let spare = findings(&checked(&dir), "ui/parts/spare.html");
    assert!(
        spare
            .iter()
            .any(|f| f.0 == Severity::Error && f.1.contains("part=\"spare\"")),
        "{spare:?}"
    );

    // A part of no slot.
    fs::write(dir.join("ui/parts/osc.html"), part("osc", "osc", "")).unwrap();
    let osc = findings(&checked(&dir), "ui/parts/osc.html");
    assert!(osc[0].1.contains("no slot of the project"), "{osc:?}");
    fs::remove_file(dir.join("ui/parts/osc.html")).unwrap();
    fs::remove_file(dir.join("ui/parts/spare.html")).unwrap();

    // A slot in a composite: its part rooted at each instance.
    let controls = "      <signal-scope bind=\".out\"></signal-scope>\n      <signal-value bind=\"/nothing.x\"></signal-value>\n";
    fs::write(
        dir.join("ui/parts/rack.fx.html"),
        part("rack.fx", "rack/fx", controls),
    )
    .unwrap();
    let rack = findings(&checked(&dir), "ui/parts/rack.fx.html");
    let inactive: Vec<&String> = rack.iter().map(|f| &f.1).collect();
    assert_eq!(rack.len(), 2, "{rack:?}");
    assert!(inactive[0].contains("/rack1/fx/nothing.x"), "{rack:?}");
    assert!(inactive[1].contains("/rack2/fx/nothing.x"), "{rack:?}");

    // Relative binds are a part's: in a host panel, an error.
    fs::write(dir.join("ui/main.html"), MAIN.replace("/osc.freq", ".freq")).unwrap();
    let main = findings(&checked(&dir), "ui/main.html");
    assert_eq!(main.len(), 1);
    assert!(main[0].1.contains("only a slot's part"), "{main:?}");
    let _ = fs::remove_dir_all(&dir);
}
