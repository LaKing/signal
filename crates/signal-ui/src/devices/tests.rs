use std::fs;
use std::path::Path;

use serde_json::json;
use signal_audio::{DeviceInfo, Direction};
use signal_output::{Placement, RoleBinding};

use super::edit::{route, unroute, write_local};
use super::local::{parse_local, read_local};
use super::{LOCAL_FILE, effective, effective_setup, local_json, sound_system};
use crate::setup::{DeviceEntry, PlayEntry, Setup};

use signal_audio::ConfigRange;

fn output(name: &str, id: &str, channels: u16, default: bool) -> DeviceInfo {
    DeviceInfo {
        name: name.to_owned(),
        id: Some(id.to_owned()),
        direction: Direction::Output,
        default,
        rate: Some(48_000),
        configs: vec![ConfigRange {
            channels,
            min_rate: 44_100,
            max_rate: 192_000,
            buffer: Some((15, 4096)),
            sample_format: "f32".to_owned(),
        }],
    }
}

fn ssl() -> DeviceInfo {
    output("SSL 2+ MKII", "coreaudio:ssl", 4, false)
}

fn entry(device: &DeviceInfo) -> DeviceEntry {
    DeviceEntry {
        name: device.name.clone(),
        id: device.id.clone(),
        signature: String::new(),
    }
}

#[test]
fn roles_on_the_clock_another_device_or_an_absent_one() {
    let speakers = output("MacBook Pro Speakers", "coreaudio:spk", 2, true);
    let devices = vec![speakers.clone(), ssl()];
    let mut setup = Setup {
        output: Some(entry(&ssl())),
        output_channels: Some(vec![1, 2]),
        ..Setup::default()
    };
    setup.play.insert(
        "cue".to_owned(),
        PlayEntry {
            channels: vec![3, 4],
            device: None,
            ..PlayEntry::default()
        },
    );
    setup.play.insert(
        "alt".to_owned(),
        PlayEntry {
            channels: vec![1, 2],
            device: Some(entry(&speakers)),
            ..PlayEntry::default()
        },
    );
    setup.play.insert(
        "here".to_owned(),
        PlayEntry {
            channels: vec![3, 4],
            device: Some(entry(&ssl())),
            ..PlayEntry::default()
        },
    );
    setup.play.insert(
        "gone".to_owned(),
        PlayEntry {
            channels: vec![1, 2],
            device: Some(DeviceEntry {
                name: "BlackHole".to_owned(),
                id: Some("x".to_owned()),
                signature: String::new(),
            }),
            ..PlayEntry::default()
        },
    );
    let system = sound_system(&setup, &devices);
    assert_eq!(system.roles["main"], RoleBinding::clock(vec![1, 2]));
    assert_eq!(system.roles["cue"], RoleBinding::clock(vec![3, 4]));
    assert_eq!(system.roles["here"].placement, Placement::Clock);
    assert_eq!(
        system.roles["alt"].placement,
        Placement::Other("MacBook Pro Speakers".to_owned())
    );
    assert!(matches!(
        system.roles["gone"].placement,
        Placement::Missing(..)
    ));
}

/// ADR 0038 §7: `side: capture` binds a capture role in the Setup's
/// `[capture.<role>]`, its device as given; the project scope is
/// refused for it.
#[test]
fn a_capture_route_writes_the_setup_capture_table() {
    let mut setup = Setup {
        output: Some(entry(&ssl())),
        ..Setup::default()
    };
    let at2020 = json!({"name": "AT2020USB+", "id": "coreaudio:at", "signature": ""});
    let routed = route(
        &json!({"side": "capture", "role": "input", "channels": [1], "device": at2020}),
        &mut setup,
        None,
    )
    .unwrap();
    assert!(routed.setup_changed);
    assert_eq!(setup.capture["input"].channels, vec![1]);
    assert_eq!(
        setup.capture["input"]
            .device
            .as_ref()
            .map(|d| d.name.as_str()),
        Some("AT2020USB+")
    );
    assert!(setup.play.is_empty());
    let refused = route(
        &json!({"side": "capture", "role": "input", "channels": [1], "scope": "project"}),
        &mut setup,
        None,
    )
    .unwrap_err();
    // The project scope writes devices.local.toml: a folder is needed.
    assert_eq!(refused.code, "no-project");
    assert!(
        route(
            &json!({"side": "middle", "role": "x", "channels": [1]}),
            &mut setup,
            None
        )
        .is_err()
    );
}

#[test]
fn a_route_on_the_machine_writes_the_setup_main_by_its_short_form() {
    let mut setup = Setup {
        output: Some(entry(&ssl())),
        ..Setup::default()
    };
    let routed = route(
        &json!({"role": "cue", "channels": [3, 4]}),
        &mut setup,
        None,
    )
    .unwrap();
    assert!(routed.setup_changed);
    assert_eq!(
        setup.play["cue"],
        PlayEntry {
            channels: vec![3, 4],
            device: None,
            ..PlayEntry::default()
        }
    );
    // The clock device named is written as none.
    route(
        &json!({"role": "cue", "channels": [3, 4], "device": {"name": "SSL 2+ MKII", "id": "coreaudio:ssl", "signature": ""}}),
        &mut setup,
        None,
    )
    .unwrap();
    assert_eq!(setup.play["cue"].device, None);
    route(
        &json!({"role": "main", "channels": [1, 2]}),
        &mut setup,
        None,
    )
    .unwrap();
    assert_eq!(setup.output_channels, Some(vec![1, 2]));
    assert!(!setup.play.contains_key("main"));
    let text = setup.to_toml();
    assert!(text.contains("[play.cue]\nchannels = [3, 4]"), "{text}");
    let (read, problems) = Setup::parse(&text, Path::new("setup.toml"));
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(read, setup);
    unroute(&json!({"role": "cue"}), &mut setup, None).unwrap();
    assert!(setup.play.is_empty());
    for bad in [
        json!({"role": "Cue", "channels": [3]}),
        json!({"role": "cue", "channels": []}),
        json!({"role": "cue", "channels": [0]}),
        json!({"role": "cue", "channels": [3, 3]}),
        json!({"role": "cue", "channels": [3], "scope": "galaxy"}),
        json!({"channels": [3]}),
    ] {
        assert!(route(&bad, &mut setup, None).is_err(), "{bad}");
    }
}

#[test]
fn a_route_for_this_project_writes_devices_local_toml_over_the_setup() {
    let dir = std::env::temp_dir().join(format!("signal-devices-local-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(LOCAL_FILE),
        "# mine\n[plane.\"id:x\"]\nat = [1, 2]\n",
    )
    .unwrap();
    let mut setup = Setup::default();
    setup.play.insert(
        "cue".to_owned(),
        PlayEntry {
            channels: vec![3, 4],
            device: None,
            ..PlayEntry::default()
        },
    );
    let routed = route(
        &json!({"role": "cue", "channels": [4, 3], "scope": "project"}),
        &mut setup,
        Some(&dir),
    )
    .unwrap();
    assert!(routed.local_written && !routed.setup_changed);
    let text = fs::read_to_string(dir.join(LOCAL_FILE)).unwrap();
    assert!(
        text.starts_with("# mine\n[plane.\"id:x\"]\nat = [1, 2]\n"),
        "{text}"
    );
    assert!(text.contains("[play.cue]\nchannels = [4, 3]\n"), "{text}");
    let (merged, problems) = effective_setup(&setup, &dir);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(merged.play["cue"].channels, vec![4, 3]);
    // The Setup itself is untouched.
    assert_eq!(setup.play["cue"].channels, vec![3, 4]);
    unroute(
        &json!({"role": "cue", "scope": "project"}),
        &mut setup,
        Some(&dir),
    )
    .unwrap();
    let (merged, _) = effective_setup(&setup, &dir);
    assert_eq!(merged.play["cue"].channels, vec![3, 4]);
    let _ = fs::remove_dir_all(&dir);
}

/// ADR 0038 §6, §7: a capture role bound for this project only:
/// `[capture.<role>]` in devices.local.toml, merged over the Setup's key
/// by key, and removed again; the Setup untouched.
#[test]
fn a_capture_route_for_this_project_writes_devices_local_toml() {
    let dir = std::env::temp_dir().join(format!(
        "signal-devices-local-capture-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mic = json!({"name": "AT2020USB+", "id": "coreaudio:at", "signature": ""});
    let mut setup = Setup::default();
    setup.capture.insert(
        "voice".to_owned(),
        PlayEntry {
            channels: vec![1],
            device: None,
            ..PlayEntry::default()
        },
    );
    let routed = route(
        &json!({"side": "capture", "role": "voice", "channels": [2], "device": mic, "scope": "project"}),
        &mut setup,
        Some(&dir),
    )
    .unwrap();
    assert!(routed.local_written && !routed.setup_changed);
    let text = fs::read_to_string(dir.join(LOCAL_FILE)).unwrap();
    assert!(text.contains("[capture.voice]\nchannels = [2]\n"), "{text}");
    let (merged, problems) = effective_setup(&setup, &dir);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(merged.capture["voice"].channels, vec![2]);
    assert_eq!(
        merged.capture["voice"].device.as_ref().unwrap().name,
        "AT2020USB+"
    );
    assert_eq!(setup.capture["voice"].channels, vec![1]);
    // Key by key: a device alone keeps the Setup's channels.
    let (local, _) =
        parse_local("[capture.voice]\ndevice = { name = \"Mic\", signature = \"\" }\n");
    assert_eq!(effective(&setup, &local).capture["voice"].channels, vec![1]);
    let local_json = local_json(&dir);
    assert_eq!(local_json["capture"]["voice"]["channels"], json!([2]));
    unroute(
        &json!({"side": "capture", "role": "voice", "scope": "project"}),
        &mut setup,
        Some(&dir),
    )
    .unwrap();
    let (merged, _) = effective_setup(&setup, &dir);
    assert_eq!(merged.capture["voice"].channels, vec![1]);
    // On the machine scope, the Setup's own binding goes.
    let routed = unroute(
        &json!({"side": "capture", "role": "voice"}),
        &mut setup,
        None,
    )
    .unwrap();
    assert!(routed.setup_changed && setup.capture.is_empty());
    let _ = fs::remove_dir_all(&dir);
}

/// Moving a role to other channels changes its channels and device
/// only: its layout, adapter and `prefer` (the mix) stay, on both
/// scopes.
#[test]
fn a_route_keeps_the_mix() {
    let text = "version = 1\n[play.main]\nchannels = [1, 2]\nlayout = \"stereo\"\nadapter = { kind = \"direct\" }\nprefer = \"adapter\"\n";
    let (mut setup, problems) = Setup::parse(text, Path::new("setup.toml"));
    assert!(problems.is_empty(), "{problems:?}");
    route(
        &json!({"role": "main", "channels": [3, 4]}),
        &mut setup,
        None,
    )
    .unwrap();
    let main = &setup.play["main"];
    assert_eq!(main.channels, vec![3, 4]);
    assert_eq!(main.layout.as_deref(), Some("stereo"));
    assert_eq!(main.prefer.as_deref(), Some("adapter"));
    assert_eq!(main.adapter(), signal_output::layouts::Adapter::Direct);
    assert_eq!(setup.output_channels, None);
    let read = Setup::parse(&setup.to_toml(), Path::new("setup.toml")).0;
    assert_eq!(read, setup);

    let dir = std::env::temp_dir().join(format!("signal-devices-mix-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(LOCAL_FILE),
        "# mine\n[play.cue]\nchannels = [1, 2] # first pair\nlayout = \"stereo\"\nadapter = { kind = \"direct\" }\nprefer = \"author\"\n",
    )
    .unwrap();
    let mut setup = Setup::default();
    let message = json!({"role": "cue", "channels": [3, 4], "scope": "project"});
    route(&message, &mut setup, Some(&dir)).unwrap();
    let written = fs::read_to_string(dir.join(LOCAL_FILE)).unwrap();
    let (local, problems) = read_local(&dir);
    assert!(problems.is_empty(), "{problems:?}");
    let cue = &local.play["cue"];
    assert_eq!(cue.channels.as_deref(), Some(&[3, 4][..]), "{written}");
    assert_eq!(cue.layout.as_deref(), Some("stereo"), "{written}");
    assert_eq!(cue.prefer.as_deref(), Some("author"), "{written}");
    assert!(cue.adapter.is_some(), "{written}");
    assert!(written.starts_with("# mine\n"), "{written}");
    // Three channels: the stereo layout no longer fits and goes.
    let message = json!({"role": "cue", "channels": [3, 4, 5], "scope": "project"});
    route(&message, &mut setup, Some(&dir)).unwrap();
    let (local, _) = read_local(&dir);
    assert_eq!(local.play["cue"].layout, None);
    assert!(local.play["cue"].adapter.is_some());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_local_override_of_main_replaces_output_channels() {
    let setup = Setup {
        output_channels: Some(vec![1, 2]),
        ..Setup::default()
    };
    let (local, problems) =
        parse_local("[play.main]\nchannels = [3, 4]\n[play.Bad]\nchannels = [1]\n");
    assert_eq!(problems.len(), 1);
    let merged = effective(&setup, &local);
    let system = sound_system(&merged, &[]);
    assert_eq!(system.roles["main"].channels, vec![3, 4]);
    // A device named for main is the clock (one clocked device).
    let (local, _) =
        parse_local("[play.main]\ndevice = { name = \"Speakers\", id = \"coreaudio:spk\" }\n");
    let merged = effective(&setup, &local);
    assert_eq!(
        merged.output.as_ref().map(|d| d.name.as_str()),
        Some("Speakers")
    );
    assert_eq!(
        merged.play["main"],
        PlayEntry {
            channels: vec![1, 2],
            device: None,
            ..PlayEntry::default()
        }
    );
    assert_eq!(
        sound_system(&merged, &[]).roles["main"].placement,
        Placement::Clock
    );
}

#[test]
fn the_gitignore_line_is_written_once_inside_a_work_tree_only() {
    let base = std::env::temp_dir().join(format!("signal-devices-git-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let project = base.join("song");
    fs::create_dir_all(base.join(".git")).unwrap();
    fs::create_dir_all(&project).unwrap();
    // A state folder outside any project (a `.signal` project's,
    // `crate::local_state`) inside the work tree gains no line.
    let state = base.join("Local/0123456789abcdef0123456789abcdef");
    fs::create_dir_all(&state).unwrap();
    let mut notes = Vec::new();
    write_local(&state, "play", "cue", Some((&[3, 4], None)), &mut notes).unwrap();
    assert!(notes.is_empty() && !state.join(".gitignore").exists());
    fs::write(project.join("project.toml"), "").unwrap();
    write_local(&project, "play", "cue", Some((&[3, 4], None)), &mut notes).unwrap();
    assert_eq!(notes.len(), 1);
    write_local(
        &project,
        "play",
        "monitor",
        Some((&[3, 4], None)),
        &mut notes,
    )
    .unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(
        fs::read_to_string(project.join(".gitignore")).unwrap(),
        "devices.local.toml\n"
    );
    let _ = fs::remove_dir_all(&base);
}

/// ADR 0038 §4–6: `[play.<role>]`'s `layout` and `adapter` read into the
/// role's binding; `devices.local.toml` overrides them key by key; a bad
/// adapter makes the table reported; written back as they were.
#[test]
fn layouts_and_adapters_are_read_merged_and_written() {
    use signal_output::layouts::Adapter;
    let path = std::path::Path::new("setup.toml");
    let text = "version = 1\n[play.main]\nchannels = [1, 2]\nlayout = \"stereo\"\nadapter = { lfe = -10, trim = -3 }\nprefer = \"adapter\"\n";
    let (setup, problems) = Setup::parse(text, path);
    assert!(problems.is_empty(), "{problems:?}");
    let main = &sound_system(&setup, &[]).roles["main"];
    assert_eq!(main.layout.as_deref(), Some("stereo"));
    assert_eq!(
        main.adapter,
        Adapter::Itu {
            lfe: Some(-10.0),
            trim: -3.0
        }
    );
    let (local, problems) = parse_local("[play.main]\nadapter = { kind = \"direct\" }\n");
    assert!(problems.is_empty(), "{problems:?}");
    let merged = effective(&setup, &local);
    let main = &sound_system(&merged, &[]).roles["main"];
    assert_eq!(main.adapter, Adapter::Direct);
    assert_eq!(main.channels, [1, 2], "the Setup's channels kept");
    let (_, problems) = Setup::parse(
        "version = 1\n[play.main]\nchannels = [1, 2]\nadapter = { kind = \"bass\" }\n",
        path,
    );
    assert!(
        problems.iter().any(|p| p.contains("adapter: kind `bass`")),
        "{problems:?}"
    );
    let (_, problems) = Setup::parse(
        "version = 1\n[play.main]\nchannels = [1, 2]\nadapter = [{ kind = \"matrix\", from = \"5.1\", rows = { l = { l = 1, c = 0.5 }, r = { r = 1, c = 0.5 } } }]\n",
        path,
    );
    assert!(problems.is_empty(), "{problems:?}");
    let written = toml::to_string(&setup.play["main"]).unwrap();
    assert!(
        written.contains("layout = \"stereo\"") && written.contains("prefer = \"adapter\""),
        "{written}"
    );
    assert!(
        written.contains("lfe = -10") && written.contains("trim = -3"),
        "{written}"
    );
}
