//! M2.5-1 AC1: the Setup file round-trips, falls back to defaults with a
//! reason for anything it cannot read, and is written atomically.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use signal_engine::{Computation, RtPolicy};
use signal_ui::setup::{DeviceEntry, GpuDevices, PlayEntry, Setup, SetupFile, Window, setup_path};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("signal-setup-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn full() -> Setup {
    Setup {
        output: Some(DeviceEntry {
            name: "DELL U3219Q".to_owned(),
            id: Some("coreaudio:dell-2".to_owned()),
            signature: "2 ch, 48000 Hz".to_owned(),
        }),
        input: Some(DeviceEntry {
            name: "SSL 2+ MKII".to_owned(),
            id: None,
            signature: "2 ch, 44100-192000 Hz".to_owned(),
        }),
        buffer: 256,
        buffer_device: false,
        cpu_workers: Some(4),
        output_channels: Some(vec![3, 4]),
        last_project: Some(PathBuf::from("/Users/me/projects/kick")),
        window: Some(Window {
            width: 900.5,
            height: 640.0,
        }),
        rt_policy: RtPolicy::Semaphore,
        rt_computation: Computation::from_fraction(0.75).unwrap(),
        gpu_devices: GpuDevices::Only(vec!["metal-apple-m5-max".to_owned(), "1".to_owned()]),
        play: [(
            "cue".to_owned(),
            PlayEntry {
                channels: vec![3, 4],
                device: None,
                ..Default::default()
            },
        )]
        .into(),
        // ADR 0038 §7: a capture role on another input.
        capture: [(
            "voice".to_owned(),
            PlayEntry {
                channels: vec![1],
                device: Some(DeviceEntry {
                    name: "AT2020USB+".to_owned(),
                    id: Some("coreaudio:at2020".to_owned()),
                    signature: String::new(),
                }),
                ..Default::default()
            },
        )]
        .into(),
    }
}

/// M2.7-2 (AC7): `gpu_devices` is `"all"` or a list of adapter ids or
/// indices; anything else falls back to all with a reason; it is written
/// only when it limits the devices, and kept by a save.
#[test]
fn gpu_devices_limit_the_adapters() {
    let (setup, problems) = parse("gpu_devices = [\"metal-apple-m5-max\", 2]\n");
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        setup.gpu_devices,
        GpuDevices::Only(vec!["metal-apple-m5-max".to_owned(), "2".to_owned()])
    );
    assert_eq!(
        parse("gpu_devices = []\n").0.gpu_devices,
        GpuDevices::Only(Vec::new())
    );
    assert_eq!(
        parse("gpu_devices = \"all\"\n").0.gpu_devices,
        GpuDevices::All
    );
    let (setup, problems) = parse("gpu_devices = \"first\"\n");
    assert_eq!(setup.gpu_devices, GpuDevices::All);
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0].starts_with("setup.toml: gpu_devices: must be \"all\""),
        "{problems:?}"
    );
    assert!(!Setup::default().to_toml().contains("gpu_devices"));
    let text = full().to_toml();
    assert!(
        text.contains("gpu_devices = [\"metal-apple-m5-max\", \"1\"]"),
        "{text}"
    );
}

/// M2.7-1 (C1): the advanced keys `rt_policy` and `rt_computation` read,
/// fall back with a reason, and are written only when not the default.
#[test]
fn the_wake_policy_and_computation_are_advanced_keys() {
    let (setup, problems) = parse("rt_policy = \"fanout\"\nrt_computation = 0.5\n");
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(setup.rt_policy, RtPolicy::Fanout);
    assert_eq!(setup.rt_computation.fraction(), 0.5);
    assert_eq!(
        parse("rt_computation = 1\n").0.rt_computation.fraction(),
        1.0
    );
    for name in ["park50", "budget-spin", "semaphore", "fanout"] {
        let (setup, problems) = parse(&format!("rt_policy = \"{name}\"\n"));
        assert!(problems.is_empty());
        assert_eq!(setup.rt_policy.name(), name);
    }
    let (setup, mut problems) = parse("rt_policy = \"spin\"\nrt_computation = 1.5\n");
    assert_eq!(setup, Setup::default());
    problems.sort_unstable();
    assert_eq!(
        problems,
        [
            "setup.toml: rt_computation: must be a fraction of the period above 0 and at most 1; using the default",
            "setup.toml: rt_policy: must be one of park50, budget-spin, semaphore, fanout; using the default"
        ]
    );
    // The default Setup writes neither key.
    let text = Setup::default().to_toml();
    assert!(!text.contains("rt_"), "{text}");
    assert!(full().to_toml().contains("rt_policy = \"semaphore\""));
}

/// ADR 0036: `buffer = "device"` follows the device's current buffer; it
/// is written back as it was read, and anything else not a number of frames
/// falls back with a reason.
#[test]
fn the_buffer_can_follow_the_device() {
    let (setup, problems) = parse("buffer = \"device\"\n");
    assert!(problems.is_empty(), "{problems:?}");
    assert!(setup.buffer_device);
    assert_eq!(setup.buffer, Setup::default().buffer);
    assert!(
        setup.to_toml().contains("buffer = \"device\""),
        "{}",
        setup.to_toml()
    );
    assert_eq!(parse(&setup.to_toml()), (setup, Vec::new()));
    assert!(Setup::default().to_toml().contains("buffer = 128"));
    for bad in ["buffer = 0\n", "buffer = -4\n", "buffer = \"auto\"\n"] {
        let (setup, problems) = parse(bad);
        assert_eq!(setup, Setup::default(), "{bad}");
        assert_eq!(problems.len(), 1, "{bad}");
        assert!(problems[0].contains("\"device\""), "{problems:?}");
    }
}

fn parse(text: &str) -> (Setup, Vec<String>) {
    Setup::parse(text, Path::new("setup.toml"))
}

#[test]
fn default_and_full_setups_round_trip() {
    let dir = scratch("round-trip");
    let path = dir.join("Signal/setup.toml");
    for setup in [Setup::default(), full()] {
        setup.save(&path).unwrap();
        assert_eq!(Setup::load(&path), (setup, Vec::new()));
    }
    // A missing file is the default, with nothing to report.
    assert_eq!(
        Setup::load(&dir.join("absent.toml")),
        (Setup::default(), Vec::new())
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn what_does_not_read_falls_back_with_a_reason() {
    let (setup, problems) = parse("buffer = [");
    assert_eq!(setup, Setup::default());
    assert!(
        problems[0].starts_with("setup.toml: not valid TOML ("),
        "{problems:?}"
    );

    let (setup, problems) = parse("version = 2\nbuffer = 64\n");
    assert_eq!(setup, Setup::default());
    assert_eq!(
        problems,
        ["setup.toml: version 2 is not 1; using the default Setup"]
    );

    // Each bad key falls back alone; the good ones are kept.
    let (setup, problems) = parse(
        "version = 1\nbuffer = \"lots\"\noutput_channels = [0, 1]\ncolour = \"red\"\n\
         last_project = \"/p\"\n[window]\nwidth = -1.0\nheight = 10.0\n\
         [output]\nname = \"Speakers\"\nchannels = 2\n[input]\nname = \"Mic\"\n",
    );
    assert_eq!(
        setup,
        Setup {
            last_project: Some(PathBuf::from("/p")),
            input: Some(DeviceEntry {
                name: "Mic".to_owned(),
                id: None,
                signature: String::new(),
            }),
            ..Setup::default()
        }
    );
    let mut keys: Vec<&str> = problems
        .iter()
        .map(|p| p.split(':').nth(1).unwrap().trim())
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "buffer",
            "output",
            "output_channels",
            "unknown key 'colour'; kept in the file, not used",
            "window"
        ],
        "{problems:#?}"
    );
    assert!(problems.iter().all(|p| p.starts_with("setup.toml: ")));

    // CPU workers: "auto" or a number of threads, at least 1.
    assert_eq!(parse("cpu_workers = \"auto\"\n").0.cpu_workers, None);
    assert_eq!(parse("cpu_workers = 3\n").0.cpu_workers, Some(3));
    for bad in ["cpu_workers = 0\n", "cpu_workers = \"many\"\n"] {
        let (setup, problems) = parse(bad);
        assert_eq!(setup.cpu_workers, None);
        assert_eq!(
            problems,
            [
                "setup.toml: cpu_workers: must be \"auto\" or a number of at least 1; using the default"
            ]
        );
    }
}

/// Review 2026-11-01: a Setup file that did not read wholly is kept as
/// `setup.toml.bad-<n>` before the first save replaces it (the next free
/// n; once per reading), unknown keys and tables are written back, and a
/// file that could not be read is never replaced.
#[test]
fn a_save_keeps_what_did_not_read() {
    let dir = scratch("keeps");
    let path = dir.join("setup.toml");
    let bad = "version = 1\nbuffer = \"lots\"\n";
    fs::write(&path, bad).unwrap();
    fs::write(dir.join("setup.toml.bad-1"), "older").unwrap();
    let (mut setup, problems, mut file) = SetupFile::load(&path);
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(
        file.save(&mut setup).unwrap(),
        [dir.join("setup.toml.bad-2")]
    );
    assert_eq!(
        fs::read_to_string(dir.join("setup.toml.bad-2")).unwrap(),
        bad
    );
    assert_eq!(
        fs::read_to_string(dir.join("setup.toml.bad-1")).unwrap(),
        "older"
    );
    assert!(file.save(&mut setup).unwrap().is_empty(), "kept once");
    assert_eq!(Setup::load(&path), (Setup::default(), Vec::new()));

    // Unknown keys and tables survive, beside the known ones; nothing kept.
    fs::write(
        &path,
        "version = 1\nbuffer = 64\nfuture = 3\n[later]\nx = \"y\"\n",
    )
    .unwrap();
    let (mut setup, problems, mut file) = SetupFile::load(&path);
    assert_eq!(problems.len(), 2, "{problems:?}");
    setup.buffer = 256;
    assert!(file.save(&mut setup).unwrap().is_empty());
    let text = fs::read_to_string(&path).unwrap();
    let table: toml::Table = text.parse().unwrap();
    assert_eq!(table["future"].as_integer(), Some(3), "{text}");
    assert_eq!(table["later"]["x"].as_str(), Some("y"), "{text}");
    assert_eq!(Setup::load(&path).0.buffer, 256);
    // A plain key sorting after the Setup's own tables stays top-level.
    fs::write(&path, "version = 1\nzeta = 1\n").unwrap();
    let (mut setup, _, mut file) = SetupFile::load(&path);
    setup.window = Some(Window {
        width: 800.0,
        height: 600.0,
    });
    file.save(&mut setup).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    let table: toml::Table = text.parse().unwrap();
    assert_eq!(table["zeta"].as_integer(), Some(1), "{text}");
    assert_eq!(Setup::load(&path).0.window, setup.window, "{text}");

    // Unreadable: refused, the file unchanged.
    fs::write(&path, "version = 1\nbuffer = 512\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    let (mut setup, problems, mut file) = SetupFile::load(&path);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(problems.len(), 1, "{problems:?}");
    let refused = file.save(&mut setup).unwrap_err();
    assert!(refused.contains("not replaced"), "{refused}");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "version = 1\nbuffer = 512\n"
    );
    fs::remove_dir_all(&dir).unwrap();
}

/// The audit of 2026-12-15 (P5): an edit made while Signal runs that does
/// not read is kept too, before the next save replaces it.
#[test]
fn a_save_keeps_an_edit_with_a_typo() {
    let dir = scratch("typo");
    let path = dir.join("setup.toml");
    fs::write(&path, "version = 1\nbuffer = 512\n").unwrap();
    let (mut setup, _, mut file) = SetupFile::load(&path);
    let typo = "version = 1\nbuffer = 512\n[play.surround\nchannels = [1, 2]\n";
    fs::write(&path, typo).unwrap();
    let kept = file.save(&mut setup).unwrap();
    assert_eq!(kept, [dir.join("setup.toml.bad-1")]);
    assert_eq!(fs::read_to_string(&kept[0]).unwrap(), typo);
    assert!(file.save(&mut setup).unwrap().is_empty(), "kept once");
    fs::remove_dir_all(&dir).unwrap();
}

/// A Setup that did not read at the start, edited into another that does
/// not read before the first save: both are kept.
#[test]
fn a_save_keeps_both_when_a_bad_setup_was_edited_into_another() {
    let dir = scratch("bad-twice");
    let path = dir.join("setup.toml");
    let (first, second) = ("version = 1\nbuffer = \n", "version = 1\n[play\n");
    fs::write(&path, first).unwrap();
    let (mut setup, _, mut file) = SetupFile::load(&path);
    fs::write(&path, second).unwrap();
    let kept = file.save(&mut setup).unwrap();
    let texts: Vec<_> = kept
        .iter()
        .map(|k| fs::read_to_string(k).unwrap())
        .collect();
    assert_eq!(texts, [first, second]);
    assert!(file.save(&mut setup).unwrap().is_empty(), "kept once");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_write_is_atomic() {
    let dir = scratch("atomic");
    let path = dir.join("setup.toml");
    full().save(&path).unwrap();
    let names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        names,
        [OsString::from("setup.toml")],
        "no temporary file is left"
    );

    // A write that cannot complete leaves the old file as it was.
    let before = fs::read(&path).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let failed = Setup::default().save(&path);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(failed.is_err());
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_flag_then_the_environment_then_application_support() {
    let home = Some(OsString::from("/Users/me"));
    let env = Some(OsString::from("/tmp/env.toml"));
    assert_eq!(
        setup_path(Some(Path::new("flag.toml")), env.clone(), home.clone()),
        Ok(PathBuf::from("flag.toml"))
    );
    assert_eq!(
        setup_path(None, env, home.clone()),
        Ok(PathBuf::from("/tmp/env.toml"))
    );
    assert_eq!(
        setup_path(None, None, home),
        Ok(PathBuf::from(
            "/Users/me/Library/Application Support/Signal/setup.toml"
        ))
    );
    assert!(setup_path(None, None, None).is_err());
}

/// ADR 0038 §4 (M4.1): `[play.<role>]` binds a role to device channels
/// (and a device); a table that does not read is reported and ignored
/// alone (an unknown layout among them).
#[test]
fn play_tables_bind_roles_to_device_channels() {
    let (setup, problems) = parse(
        "version = 1\n[play.cue]\nchannels = [3, 4]\n\
         [play.alt]\nchannels = [1, 2]\ndevice = { name = \"Speakers\", id = \"coreaudio:spk\" }\n\
         [play.zero]\nchannels = [0]\n[play.Wide]\nchannels = [1]\n\
         [play.surround]\nchannels = [1, 2]\nlayout = \"hexa\"\n[play.none]\n",
    );
    assert_eq!(
        setup.play.keys().map(String::as_str).collect::<Vec<_>>(),
        ["alt", "cue"]
    );
    assert_eq!(setup.play["cue"].channels, vec![3, 4]);
    assert_eq!(
        setup.play["alt"].device.as_ref().map(|d| d.name.as_str()),
        Some("Speakers")
    );
    let mut problems = problems;
    problems.sort();
    assert_eq!(
        problems,
        [
            "setup.toml: play.Wide: a role is [a-z][a-z0-9_]*; ignored",
            "setup.toml: play.none: channels is missing; ignored",
            "setup.toml: play.surround: layout is mono, stereo, quad, 5.1 or 7.1; ignored",
            "setup.toml: play.zero: device channels count from 1; ignored",
        ]
    );
}

/// ADR 0057: a role may be bound outside audio: `artnet` on a `dmx` role,
/// `osc` and `midi` on control roles, without `channels`; each checked as
/// it is read, and written back.
#[test]
fn external_roles_bind_without_channels() {
    let (setup, problems) = Setup::parse(
        "[play.lights]\nartnet = \"2.0.0.1/3\"\n\
         [capture.surface]\nosc = \"0.0.0.0:9000\"\n\
         [capture.keys]\nmidi = \"Arturia\"\n",
        Path::new("setup.toml"),
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(setup.play["lights"].artnet.as_deref(), Some("2.0.0.1/3"));
    assert_eq!(
        setup.capture["surface"].osc.as_deref(),
        Some("0.0.0.0:9000")
    );
    assert_eq!(setup.capture["keys"].midi.as_deref(), Some("Arturia"));
    let (again, problems) = Setup::parse(&setup.to_toml(), Path::new("setup.toml"));
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(again.play, setup.play);
    assert_eq!(again.capture, setup.capture);
    for (text, said) in [
        ("[play.lights]\nartnet = \"lamp\"\n", "artnet"),
        ("[capture.surface]\nosc = \"9000\"\n", "osc is"),
        (
            "[play.cue]\ndevice = { name = \"X\" }\n",
            "channels is missing",
        ),
    ] {
        let (_, problems) = Setup::parse(text, Path::new("setup.toml"));
        assert!(
            problems.iter().any(|p| p.contains(said)),
            "{text}: {problems:?}"
        );
    }
}

/// Two Signals (or a hand edit) saving one Setup: a save keeps what the
/// other changed since this one read the file, and takes it in.
#[test]
fn a_save_keeps_another_save_since() {
    let dir = scratch("merged");
    let path = dir.join("setup.toml");
    fs::write(&path, "version = 1\nbuffer = 512\n").unwrap();
    let (mut first, _, mut first_file) = SetupFile::load(&path);
    let (mut second, _, mut second_file) = SetupFile::load(&path);
    first.output_channels = Some(vec![3, 4]);
    first.play.insert(
        "cue".to_owned(),
        PlayEntry {
            channels: vec![5, 6],
            ..PlayEntry::default()
        },
    );
    first_file.save(&mut first).unwrap();
    second.buffer = 256;
    second_file.save(&mut second).unwrap();
    let (read, problems) = Setup::load(&path);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(read.buffer, 256);
    assert_eq!(read.output_channels, Some(vec![3, 4]));
    assert_eq!(read.play["cue"].channels, vec![5, 6]);
    assert_eq!(
        second, read,
        "the saving Signal takes the other's change in"
    );
    // A setting both changed takes the saving one's; a role the other
    // removed stays removed.
    first.buffer = 1024;
    first.play.clear();
    first_file.save(&mut first).unwrap();
    second.buffer = 128;
    second_file.save(&mut second).unwrap();
    let read = Setup::load(&path).0;
    assert_eq!(read.buffer, 128);
    assert!(read.play.is_empty());
    assert_eq!(read.output_channels, Some(vec![3, 4]));
    fs::remove_dir_all(&dir).unwrap();
}
