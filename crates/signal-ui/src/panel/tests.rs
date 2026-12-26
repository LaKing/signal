use std::io;
use std::path::Path;

use signal_core::Registry;
use signal_project::Project;

use super::write::{Written, after_write, write_file, write_project, write_project_between};
use super::{Panel, SlotPort, stepped};

use std::fs;

/// ADR 0044 §7: a poly slot's ports reach its generated composite: an
/// output its sum, the `alloc` port the allocator, each voice's output
/// its own port (the card's per-voice meters).
#[test]
fn a_poly_slot_s_ports_reach_its_generated_composite() {
    let mut registry = Registry::new();
    signal_std::register(&mut registry).unwrap();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/studio-poly");
    let project = Project::load(&dir).unwrap();
    let panel = Panel::new(&project, &registry);
    let reach = |address: &str| match panel.slot_port(address) {
        Some(SlotPort::Port(port)) => port.to_string(),
        other => panic!("{address}: {other:?}"),
    };
    // ADR 0044 §6: a parameter set on the slot reaches every voice.
    let cutoff = panel.target("pad", "cutoff").expect("the pad's cutoff");
    let ports: Vec<String> = cutoff.ports.iter().map(ToString::to_string).collect();
    assert_eq!(ports.len(), 8, "{ports:?}");
    assert_eq!(ports[0], "/pad/v0/cutoff_knob.value");
    assert_eq!(ports[7], "/pad/v7/cutoff_knob.value");
    assert_eq!(reach("/pad.out"), "/pad/sum_out.sum");
    assert_eq!(reach("/pad.notes"), "/pad/alloc.notes");
    assert_eq!(reach("/pad/v3.out"), "/pad/v3/volume.out");
    assert!(reach("/pad.hz").starts_with("/pad/v0/"));
    let plan = project.plan(&registry).unwrap().plan;
    for address in ["/pad.out", "/pad/v7.out"] {
        let port = reach(address);
        assert!(
            plan.instances
                .iter()
                .any(|i| port.starts_with(&format!("{}.", i.address))),
            "{address} → {port} is in the plan"
        );
    }
}

/// ADR 0041 §10, ADR 0043: over the whole registry, a parameter is
/// stepped exactly when it has a value set; no continuous one (a generic
/// value: `std.const`, `std.scale`; a `gain_db`; a count such as `ppq`)
/// is, and the selectors are.
#[test]
fn continuous_parameters_are_not_stepped() {
    let mut registry = Registry::new();
    signal_std::register(&mut registry).unwrap();
    let mut stepped_ones = Vec::new();
    for module in registry.iter() {
        for p in module.descriptor.parameters {
            assert_eq!(
                stepped(p),
                p.values.is_some(),
                "{}.{}",
                module.descriptor.type_name,
                p.name
            );
            assert!(
                !(stepped(p) && p.name == "gain_db"),
                "{}.{} is continuous",
                module.descriptor.type_name,
                p.name
            );
            if stepped(p) {
                stepped_ones.push(format!("{}.{}", module.descriptor.type_name, p.name));
            }
        }
    }
    for selector in ["std.biquad.mode", "std.osc.shape", "std.playhead.run"] {
        assert!(
            stepped_ones.iter().any(|s| s == selector),
            "{selector}: {stepped_ones:?}"
        );
    }
    assert!(
        !stepped_ones.iter().any(|s| s.ends_with(".ppq")),
        "ppq (1 to 960) is a count, not a choice: {stepped_ones:?}"
    );
}

/// audit 2026-10-23 (writer): the auditor's interleaving, fixed. Another
/// writer has its staging file open at the shared name earlier builds
/// used (`.main.html.tmp`) with one byte of its text written; this write
/// commits exactly its own complete text and never removes, renames or
/// writes the other writer's file (before the fix it removed it, or
/// committed it as its own and returned `Ok`).
#[test]
fn a_write_never_takes_another_writers_staging_file() {
    let dir = std::env::temp_dir().join(format!("signal-panel-writers-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("main.html");
    fs::write(&path, "old").unwrap();
    let theirs = dir.join(".main.html.tmp");
    let mut second = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&theirs)
        .unwrap();
    io::Write::write_all(&mut second, b"B").unwrap();
    let a = "A".repeat(1 << 20);
    write_file(&path, &a).unwrap();
    assert_eq!(signal_project::read_regular_to_string(&path).unwrap(), a);
    assert_eq!(signal_project::read_regular(&theirs).unwrap(), b"B");
    drop(second);
    assert_eq!(
        fs::read_dir(&dir).unwrap().count(),
        2,
        "theirs and the file"
    );
    // `write_project` the same way, under the project's lock, which it
    // releases.
    fs::write(
        dir.join("project.toml"),
        "schema_version = 1\n[instances]\nout = { module = \"std.audio_out\", gain = 0.25 }\n",
    )
    .unwrap();
    let (_, after) = write_project(&dir, "out", "gain", Some(0.5), &["gain"]).unwrap();
    assert!(after.contains("gain = 0.5"), "{after}");
    assert!(
        signal_project::transaction::ProjectLock::try_acquire(&dir)
            .unwrap()
            .is_some()
    );
    fs::remove_dir_all(&dir).unwrap();
}

/// ADR 0040 (review): `write_project` compares, as the other writers
/// do. A writer that takes no lock (an editor, or any writer on a volume
/// without locks) replaces `project.toml` after the commit read it and
/// before its rename: the commit is `conflict`, the other writer's text
/// stays, and no staging file is left.
#[test]
fn a_commit_refuses_a_file_changed_before_its_rename() {
    let dir = std::env::temp_dir().join(format!("signal-panel-commit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("project.toml");
    let ours =
        "schema_version = 1\n[instances]\nout = { module = \"std.audio_out\", gain = 0.25 }\n";
    let theirs = ours.replace("0.25", "0.125");
    fs::write(&path, ours).unwrap();
    let refused = write_project_between(
        &dir,
        &[("out", "gain", Some(0.5), &["gain"][..])],
        &|_, _| true,
        &mut || {
            fs::write(&path, &theirs).unwrap();
        },
    )
    .unwrap_err();
    assert_eq!(refused.code(), "conflict", "{refused}");
    assert_eq!(
        signal_project::read_regular_to_string(&path).unwrap(),
        theirs
    );
    assert_eq!(
        fs::read_dir(&dir).unwrap().count(),
        1,
        "no staging file left"
    );
    // Read again, the same commit is written onto their text.
    let (before, after) = write_project(&dir, "out", "gain", Some(0.5), &["gain"]).unwrap();
    assert_eq!(before, theirs);
    assert!(after.contains("gain = 0.5"), "{after}");
    fs::remove_dir_all(&dir).unwrap();
}

/// Copies the folder `from` to `to`, recursively.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// Review of ADR 0040: a commit in a project that includes others
/// (two-studios, with the studio beside it) is not taken by the running
/// project. An included project's file changed on disk and not reloaded
/// yet stays the reload's to apply: the running project is not rebuilt
/// from the folder, so the diff to the folder still holds the change.
#[test]
fn a_commit_with_includes_leaves_their_changes_to_the_reload() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let base = std::env::temp_dir().join(format!("signal-panel-includes-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let dir = base.join("two-studios");
    copy_dir(&root.join("projects/two-studios"), &dir);
    copy_dir(&root.join("projects/studio"), &base.join("studio"));
    let mut registry = Registry::new();
    signal_std::register(&mut registry).unwrap();
    let mut current = Project::load(&dir).unwrap();
    let before = current.files.clone();
    let target = Panel::new(&current, &registry)
        .target("mix_l", "gain_a")
        .unwrap();
    // The included studio's bus, edited on disk and not reloaded.
    let studio = base.join("studio/project.toml");
    let text = signal_project::read_regular_to_string(&studio).unwrap();
    let edited = text.replace(
        "bus = { module = \"lib.mixer\", a_level = -6.93575,",
        "bus = { module = \"lib.mixer\", a_level = -8,",
    );
    assert_ne!(edited, text);
    fs::write(&studio, edited).unwrap();
    let order: Vec<&str> = target.order.iter().map(String::as_str).collect();
    write_project(&dir, "mix_l", "gain_a", Some(0.3), &order).unwrap();
    let written = after_write(
        Some(&mut current),
        &dir,
        &target,
        "mix_l",
        "gain_a",
        Some(0.3),
        true,
        &registry,
    );
    assert!(matches!(written, Written::NotTaken(_)), "not taken");
    assert_eq!(current.files, before, "the running project is unchanged");
    let reloaded = Project::load(&dir).unwrap();
    match signal_project::diff(&current, &reloaded, &registry).unwrap() {
        signal_project::ProjectEdit::Parameters(changes) => {
            let ports: Vec<String> = changes.iter().map(|c| c.port.to_string()).collect();
            assert!(
                ports.contains(&"/mix_l.gain_a".to_owned())
                    && ports.contains(&"/studio/bus/a_gl.db".to_owned()),
                "the reload applies the commit and the include's change: {ports:?}"
            );
        }
        edit => panic!("{edit:?}"),
    }
    fs::remove_dir_all(&base).unwrap();
}

/// M2.8-9 AC2 (`docs/ui-protocol.md` "Unsaved"): `describe`'s `base` is
/// a drag's `applied`, the last value the Controller took for every
/// port. A runner refusing that value afterwards leaves it (the value is
/// listed `applied: false`), and a later value the Controller refuses
/// keeps it. (Through the protocol a runner cannot refuse a `set`: the
/// Controller keeps at most as many commands in flight as the engine's
/// event queue holds, so the queue never overflows.)
#[test]
fn the_base_is_the_last_value_the_controller_took() {
    let mut panel = Panel::default();
    panel.drag("out", "gain", 0.3, true);
    assert_eq!(panel.dragged("out", "gain").unwrap().applied, 0.3);
    // The Controller takes 0.2; a runner refuses it.
    panel.drag("out", "gain", 0.2, true);
    panel.unsend("out", "gain", 0.2);
    let drag = panel.dragged("out", "gain").unwrap();
    assert!(!drag.sent);
    assert_eq!(drag.applied, 0.2);
    // The Controller refuses 0.1: the base stays the runner-refused 0.2.
    panel.drag("out", "gain", 0.1, false);
    assert_eq!(panel.dragged("out", "gain").unwrap().applied, 0.2);
}
