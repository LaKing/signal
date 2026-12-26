//! Projects included.

use std::fs;
use std::path::{Path, PathBuf};

use signal_core::{DirectPrimitive, ModuleDescriptor, ModuleType, PortAddress, Primitive};

use super::{alone, bits, capture, dump, has, load, plan, problems, registry, scratch, write};

/// A project using every kind of randomness the library has, so a
/// changed stream shows.
pub(super) const NOISY: &str = r#"
schema_version = 1

[project]
name = "noisy"
sample_rate = 48000
seed = 21

[instances]
clock = { module = "std.transport", bpm = 300 }
a = { module = "std.noise" }
q = { module = "std.noise" }
z = { module = "std.noise" }
rnd = { module = "std.random" }
p = { module = "std.particles" }
left = { module = "std.mix" }
right = { module = "std.add" }
out = { module = "std.audio_out", gain = 0.5 }

[wiring]
connections = [
  { from = "a.out", to = "left.a", scale = 0.3 },
  { from = "q.out", to = "left.b", scale = 0.2 },
  { from = "z.out", to = "left.c", scale = 0.1 },
  { from = "p.lost", to = "left.d" },
  { from = "left.out", to = "out.l" },
  { from = "clock.tick", to = "rnd.trigger" },
  { from = "rnd.out", to = "right.a" },
  { from = "a.out", to = "right.b", scale = 0.1 },
  { from = "right.out", to = "out.r" },
]
"#;

/// A host of `noisy` (in `noisy/`) as `m`, and of a second copy as `n`
/// when `twice`, at `rate`, with `entry` the include's extra keys.
pub(super) fn noisy_host(name: &str, entry: &str, twice: bool, rate: u32) -> PathBuf {
    let dir = scratch(name);
    let second = if twice {
        format!("n = {{ project = \"noisy\"{entry} }}\n")
    } else {
        String::new()
    };
    let r = if twice { "n.l" } else { "m.r" };
    let host = format!(
        r#"schema_version = 1

[project]
name = "host"
sample_rate = {rate}
seed = 99

[instances]
m = {{ project = "noisy"{entry} }}
{second}out = {{ module = "std.audio_out" }}

[wiring]
connections = [
  {{ from = "m.l", to = "out.l" }},
  {{ from = "{r}", to = "out.r" }},
]
"#
    );
    write(
        &dir,
        &[("project.toml", &host), ("noisy/project.toml", NOISY)],
    );
    dir
}

/// ADR 0035 test 3, with test 4's order: included under `/m`, `noisy`
/// draws the streams it draws alone and sums its sources in the same order
/// (its mixers' ports, ADR 0054), so its tap's outputs are its own audio bit for bit, on any partition and
/// thread count. The host's seed (99, or another run seed) reaches none of
/// it.
#[test]
fn an_include_draws_its_own_streams_and_sums_in_its_own_order() {
    let host = noisy_host("seeds", "", false, 48_000);
    let frames = 4_800;
    let [l, r] = alone(&host.join("noisy"), None, frames as u64);
    let plan = plan(&host);
    // The stream keys are the include's: its seed, its own addresses.
    let a = plan
        .instances
        .iter()
        .find(|i| i.address.as_str() == "/m/a")
        .unwrap();
    let key = a.stream.as_ref().unwrap();
    assert_eq!((key.seed, key.relative.as_str()), (Some(21), "/a"));
    assert!(dump(&plan).contains("\"relative\": \"/a\""));
    // The converter inside sits under its source's address.
    assert!(
        plan.instances
            .iter()
            .any(|i| i.address.as_str() == "/m/p/lost_d1")
    );
    for (k, threads) in [(1, 1), (64, 2), (256, 4), (64, 8)] {
        for seed in [99, 1] {
            let taps = capture(
                &plan,
                (48_000, seed),
                frames,
                (k, threads),
                &["/m/out.l_out", "/m/out.r_out"],
            );
            assert_eq!(bits(&taps[0]), bits(&l), "k = {k}, threads = {threads}");
            assert_eq!(bits(&taps[1]), bits(&r), "k = {k}, threads = {threads}");
        }
    }
    assert!(l.iter().any(|x| *x != 0.0) && r.iter().any(|x| *x != 0.0));
}

/// ADR 0035 test 3: another `seed` gives other streams; two same-seed
/// includes of one project are identical.
#[test]
fn seeds_scope_the_include() {
    let frames = 2_400;
    let reference = alone(
        &noisy_host("seed-ref", "", false, 48_000).join("noisy"),
        None,
        frames,
    );
    let other = noisy_host("seed-5", ", seed = 5", false, 48_000);
    let taps = capture(
        &plan(&other),
        (48_000, 99),
        frames as usize,
        (64, 1),
        &["/m/out.l_out"],
    );
    assert_ne!(
        bits(&taps[0]),
        bits(&reference[0]),
        "seed = 5 changes the streams"
    );

    let twice = noisy_host("seed-twice", ", seed = 5", true, 48_000);
    let plan = plan(&twice);
    let taps = capture(
        &plan,
        (48_000, 99),
        frames as usize,
        (64, 1),
        &["/m/out.l_out", "/n/out.l_out"],
    );
    assert_eq!(
        bits(&taps[0]),
        bits(&taps[1]),
        "the same project twice, one seed"
    );
    let streams = |prefix: &str| {
        plan.instances
            .iter()
            .filter(|i| i.address.as_str().starts_with(prefix))
            .map(|i| i.stream.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(streams("/m/"), streams("/n/"));
}

/// ADR 0035 §8, test 9: an include runs at its host's rate, which is no
/// error: a 48 kHz project in a 96 kHz host equals itself rendered alone
/// at 96 kHz, and the difference is noted.
#[test]
fn an_include_plays_at_the_host_rate_and_the_rate_is_noted() {
    let host = noisy_host("rate", "", false, 96_000);
    let frames = 4_800;
    let [l, _] = alone(&host.join("noisy"), Some(96_000), frames as u64);
    let taps = capture(
        &plan(&host),
        (96_000, 99),
        frames,
        (256, 1),
        &["/m/out.l_out"],
    );
    assert_eq!(bits(&taps[0]), bits(&l));
    let project = load(&host);
    assert_eq!(
        project.rate_notes(96_000),
        ["noisy is written for 48000 Hz and plays at 96000 Hz here"]
    );
    assert!(project.rate_notes(48_000).is_empty());
    let include = &project.includes()[0];
    assert_eq!(
        (
            include.key.as_str(),
            include.name.as_str(),
            include.sample_rate,
            include.seed
        ),
        ("m", "noisy", 48_000, 21)
    );
}

/// ADR 0035 §8, test 8: a project that includes itself, directly or
/// through another, is refused at the entry that closes the cycle, naming
/// the chain.
#[test]
fn cycles_are_refused_naming_the_chain() {
    let direct = scratch("cycle-direct");
    let me = r#"schema_version = 1
[project]
name = "me"
[instances]
me = { project = "." }
out = { module = "std.audio_out" }
"#;
    write(&direct, &[("project.toml", me)]);
    let found = problems(&direct);
    let me = fs::canonicalize(&direct).unwrap().display().to_string();
    let chain = format!("{me} → {me}");
    assert!(
        has(
            &found,
            &[
                "project.toml:5:",
                "includes a project that includes it",
                &chain
            ]
        ),
        "the chain by canonical paths: {found:#?}"
    );

    let dir = scratch("cycle-indirect");
    let a = r#"schema_version = 1
[project]
name = "a"
[instances]
b = { project = "../b" }
out = { module = "std.audio_out" }
"#;
    let b = r#"schema_version = 1
[project]
name = "b"
[instances]
a = { project = "../a" }
out = { module = "std.audio_out" }
"#;
    write(&dir, &[("a/project.toml", a), ("b/project.toml", b)]);
    let found = problems(&dir.join("a"));
    let root = fs::canonicalize(&dir).unwrap().display().to_string();
    let chain = format!("{root}/a → {root}/b → {root}/a");
    assert!(
        has(&found, &["../b/project.toml:5:", &chain]),
        "the closing entry, in b's file: {found:#?}"
    );
    assert!(
        has(&found, &["project.toml:5:", "`../b` does not load"]),
        "{found:#?}"
    );

    // The same project twice, not in a cycle, is fine.
    let twice = noisy_host("cycle-twice", "", true, 48_000);
    plan(&twice);
}

/// ADR 0035 §8, test 8: includes nest 8 deep at most; the ninth is refused.
#[test]
fn includes_nest_eight_deep_at_most() {
    let dir = scratch("depth");
    let level = |n: usize, last: usize| {
        let inner = if n < last {
            format!("inner = {{ project = \"../p{} \" }}\n", n + 1).replace(" \"", "\"")
        } else {
            String::new()
        };
        let wire = if n < last {
            "connections = [ { from = \"inner.l\", to = \"out.l\" } ]\n"
        } else {
            "connections = []\n"
        };
        format!(
            "schema_version = 1\n[project]\nname = \"p{n}\"\n[instances]\n{inner}out = {{ module = \"std.audio_out\" }}\n[wiring]\n{wire}"
        )
    };
    let texts: Vec<String> = (0..=9).map(|n| level(n, 9)).collect();
    let files: Vec<(String, &str)> = texts
        .iter()
        .enumerate()
        .map(|(n, t)| (format!("p{n}/project.toml"), t.as_str()))
        .collect();
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), *t)).collect();
    write(&dir, &files);
    let found = problems(&dir.join("p0"));
    assert!(
        has(&found, &["../p8/project.toml", "nest 8 deep at most"]),
        "p8 (depth 8) may not include p9: {found:#?}"
    );
    // Eight deep is fine: p1 hosts p2 … p9.
    plan(&dir.join("p1"));
}

/// A sink type of a test library with no registered tap.
#[derive(Default)]
pub(super) struct OtherSink;

impl DirectPrimitive for OtherSink {
    fn describe() -> ModuleDescriptor {
        ModuleDescriptor {
            type_name: "test.other_out",
            ..signal_std::AudioOut::describe()
        }
    }
    fn prepare(&mut self, _: &signal_core::PrepareContext) {}
    fn reset(&mut self) {}
    fn process(&mut self, _: &signal_core::Inputs<'_>, _: &mut signal_core::Outputs<'_>) {}
}

/// ADR 0035 §3, test 8: a project whose sink has no tap is refused as an
/// include, at the sink, in its file.
#[test]
fn a_sink_without_a_tap_is_refused() {
    let dir = scratch("no-tap");
    let inner = r#"schema_version = 1
[project]
name = "av"
[instances]
screen = { module = "test.other_out" }
"#;
    let host = r#"schema_version = 1
[project]
name = "host"
[instances]
av = { project = "av" }
out = { module = "std.audio_out" }
"#;
    write(&dir, &[("project.toml", host), ("av/project.toml", inner)]);
    let mut registry = registry();
    registry
        .register(ModuleType {
            descriptor: OtherSink::describe(),
            create: || Primitive::Direct(Box::new(OtherSink)),
        })
        .unwrap();
    // Alone it plans.
    load(&dir.join("av")).plan(&registry).unwrap();
    let found: Vec<String> = load(&dir)
        .plan(&registry)
        .err()
        .unwrap()
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(
        has(
            &found,
            &[
                "av/project.toml:5:",
                "`test.other_out` is a sink with no tap"
            ]
        ),
        "{found:#?}"
    );
}

/// ADR 0035 §1: an included project's problems are located in its files,
/// named from the host's folder, with the entry that includes it.
#[test]
fn diagnostics_are_located_in_included_files() {
    let dir = scratch("located");
    let host = r#"schema_version = 1
[project]
name = "host"
[instances]
inner = { project = "parts/inner" }
out = { module = "std.audio_out" }
"#;
    let inner = r#"schema_version = 1
[project]
name = "inner"
[instances]
v = { module = "voice" }
out = { module = "std.audio_out" }
"#;
    let voice = r#"schema_version = 1
[composite]
name = "voice"
[instances]
osc = { module = "std.sine_osc", typo = 1 }
"#;
    write(
        &dir,
        &[
            ("project.toml", host),
            ("parts/inner/project.toml", inner),
            ("parts/inner/composites/voice.toml", voice),
        ],
    );
    let found = problems(&dir);
    assert!(
        has(
            &found,
            &["parts/inner/composites/voice.toml:5:", "unknown parameter"]
        ),
        "{found:#?}"
    );
    assert!(
        has(&found, &["project.toml:5:", "`parts/inner` does not plan"]),
        "{found:#?}"
    );
    // A syntax error there stops the load, located the same way.
    write(
        &dir,
        &[("parts/inner/composites/voice.toml", "schema_version = [")],
    );
    let found = problems(&dir);
    assert!(
        has(&found, &["parts/inner/composites/voice.toml:1:"]),
        "{found:#?}"
    );
    assert!(has(&found, &["`parts/inner` does not load"]), "{found:#?}");
}

/// ADR 0035 §2: `[exports]` in `project.toml` are checked and change
/// nothing alone; included, they are the instance's ports, and an
/// exported parameter is set like a composite's. `set` overrides a
/// top-level parameter of the include; a key it does not have is an error.
#[test]
fn exports_and_set_reach_the_include() {
    let dir = scratch("exports");
    let inner = r#"schema_version = 1
[project]
name = "tone"
[instances]
osc = { module = "std.sine_osc", freq = 220 }
amp = { module = "std.gain" }
out = { module = "std.audio_out" }
[wiring]
connections = [
  { from = "osc.out", to = "amp.in" },
  { from = "amp.out", to = "out.l" },
]
[exports]
outputs = { tone = "amp.out" }
parameters = { freq = "osc.freq" }
"#;
    let host = r#"schema_version = 1
[project]
name = "host"
[instances]
t = { project = "tone", freq = 330, set = { "amp.db" = -6 } }
out = { module = "std.audio_out" }
[wiring]
connections = [ { from = "t.tone", to = "out.l" } ]
"#;
    write(
        &dir,
        &[("project.toml", host), ("tone/project.toml", inner)],
    );
    let alone = plan(&dir.join("tone"));
    let without = r#"schema_version = 1
[project]
name = "tone"
[instances]
osc = { module = "std.sine_osc", freq = 220 }
amp = { module = "std.gain" }
out = { module = "std.audio_out" }
[wiring]
connections = [
  { from = "osc.out", to = "amp.in" },
  { from = "amp.out", to = "out.l" },
]
"#;
    let plain = scratch("exports-none");
    write(&plain, &[("project.toml", without)]);
    assert_eq!(
        dump(&alone),
        dump(&plan(&plain)),
        "exports change nothing alone"
    );

    let hosted = plan(&dir);
    let parameter = |address: &str, name: &str| {
        hosted
            .instances
            .iter()
            .find(|i| i.address.as_str() == address)
            .unwrap()
            .parameters[name]
    };
    assert_eq!(parameter("/t/osc", "freq"), 330.0);
    assert_eq!(parameter("/t/amp", "db"), -6.0);
    assert_eq!(
        hosted.sources[&"/out.l".parse::<PortAddress>().unwrap()][0]
            .from
            .as_str(),
        "/t/amp.out"
    );
    // With `[exports] outputs`, the sink's channels are not exported.
    assert!(
        hosted
            .instances
            .iter()
            .any(|i| i.type_name == "std.audio_tap")
    );

    let wrong = host.replace("\"amp.db\"", "\"nope.db\"");
    write(&dir, &[("project.toml", &wrong)]);
    let found = problems(&dir);
    assert!(
        has(&found, &["project.toml:5:", "`set` key `nope.db`"]),
        "{found:#?}"
    );

    let bad = inner.replace("\"amp.out\" }", "\"amp.nope\" }");
    write(&dir, &[("tone/project.toml", &bad), ("project.toml", host)]);
    let found = problems(&dir.join("tone"));
    assert!(
        has(&found, &["project.toml:", "amp.nope"]),
        "exports are checked alone: {found:#?}"
    );
}

/// ADR 0035 §13: the manifest gains the include's files and an entry per
/// include; a project without includes has neither.
#[test]
fn the_manifest_lists_includes() {
    let host = noisy_host("manifest", "", false, 48_000);
    let project = load(&host);
    let hashes = project.include_file_hashes();
    assert_eq!(
        hashes.keys().collect::<Vec<_>>(),
        ["include:m/project.toml"]
    );
    let included = project.included_projects();
    assert_eq!(included.len(), 1);
    assert_eq!(
        (
            included[0].key.as_str(),
            included[0].path.as_str(),
            included[0].name.as_str(),
            included[0].seed
        ),
        ("m", "noisy", "noisy", 21)
    );
    let alone = load(&host.join("noisy"));
    assert!(alone.include_file_hashes().is_empty() && alone.included_projects().is_empty());
}

/// ADR 0035 §13 (phase 4): an include inside the host's folder is packed
/// at its path, so the archive loads (one outside is refused without
/// `--embed`: `crates/signal-cli/tests/two_studios.rs`).
#[test]
fn pack_takes_an_include_inside_the_folder() {
    let host = noisy_host("pack", "", false, 48_000);
    let packed = signal_project::archive::pack(&host).unwrap();
    let into = scratch("pack-unpacked");
    let _ = std::fs::remove_dir_all(&into);
    let unpacked = signal_project::archive::unpack(&packed, &into).unwrap();
    assert!(
        unpacked.files.iter().any(|f| f == "noisy/project.toml"),
        "{:?}",
        unpacked.files
    );
    signal_project::Project::load(&into).unwrap();
}

/// ADR 0035 §1, §7, §13 (phase 4): a `.signal` file included plays from its
/// unpacked copy, as the folder it was packed from does (audio bit for
/// bit), and its diagnostics name it; the watcher names an outside one's
/// file; `pack` takes one inside the folder as a file, `pack --embed`
/// embeds one from outside unpacked; a session's copy holds its files.
#[test]
fn a_signal_file_includes_as_its_folder_does() {
    let folder = noisy_host("signal-folder", "", false, 48_000);
    let base = scratch("signal-include");
    let archive = signal_project::archive::pack(&folder.join("noisy")).unwrap();
    let inside = base.join("inside");
    let host = fs::read_to_string(folder.join("project.toml"))
        .unwrap()
        .replace("project = \"noisy\"", "project = \"parts/noisy.signal\"");
    write(&inside, &[("project.toml", &host)]);
    fs::create_dir_all(inside.join("parts")).unwrap();
    fs::write(inside.join("parts/noisy.signal"), &archive).unwrap();
    let outside = base.join("outside");
    write(
        &outside,
        &[(
            "project.toml",
            &host.replace("parts/noisy.signal", "../noisy.signal"),
        )],
    );
    fs::write(base.join("noisy.signal"), &archive).unwrap();

    let want = alone(&folder, None, 4_096);
    for dir in [&inside, &outside] {
        let got = alone(dir, None, 4_096);
        assert_eq!(bits(&got[0]), bits(&want[0]), "{}", dir.display());
        assert_eq!(bits(&got[1]), bits(&want[1]), "{}", dir.display());
        let included = load(dir).included_projects();
        assert_eq!(included.len(), 1);
        assert!(included[0].path.ends_with("noisy.signal"));
    }

    // The watcher follows the outside file, not its unpacked copy.
    let watched = signal_project::live::include_dirs(&outside);
    assert_eq!(watched.len(), 1, "{watched:?}");
    assert_eq!(watched[0].0, Path::new("../noisy.signal"));
    assert!(watched[0].1.is_file());

    // Packing: inside, the file itself; from outside, embedded unpacked.
    let packed = signal_project::archive::pack(&inside).unwrap();
    let into = scratch("signal-include-packed");
    let _ = fs::remove_dir_all(&into);
    let unpacked = signal_project::archive::unpack(&packed, &into).unwrap();
    assert!(unpacked.files.iter().any(|f| f == "parts/noisy.signal"));
    assert_eq!(bits(&alone(&into, None, 4_096)[0]), bits(&want[0]));
    assert!(signal_project::archive::pack(&outside).is_err());
    let embedded = signal_project::archive::pack_embedded(&outside, None).unwrap();
    let into = scratch("signal-include-embedded");
    let _ = fs::remove_dir_all(&into);
    let unpacked = signal_project::archive::unpack(&embedded, &into).unwrap();
    assert!(
        unpacked
            .files
            .iter()
            .any(|f| f == "includes/m/project.toml"),
        "{:?}",
        unpacked.files
    );
    assert_eq!(bits(&alone(&into, None, 4_096)[1]), bits(&want[1]));

    // A session's copy holds the archive's files.
    let copy = load(&outside).session_copy();
    assert!(copy.iter().any(|f| f.path == "includes/m/project.toml"));

    // A broken archive is located at the entry.
    fs::write(base.join("noisy.signal"), b"not a zip").unwrap();
    let found = problems(&outside);
    assert!(
        has(
            &found,
            &["project.toml", "../noisy.signal", "does not unpack"]
        ),
        "{found:#?}"
    );
}

/// ADR 0035 §12: File ▸ Open Included Project lists the projects a host
/// includes or loads into slots, from its own files and its composites',
/// by key, with the path to open (a `.signal` file itself); a missing one
/// is left out.
#[test]
fn the_includes_to_open_are_listed_by_key() {
    let host = noisy_host("to-open", "", false, 48_000);
    let text = fs::read_to_string(host.join("project.toml"))
        .unwrap()
        .replace(
            "out = { module = \"std.audio_out\" }",
            "gone = { project = \"missing\" }\nout = { module = \"std.audio_out\" }",
        );
    write(
        &host,
        &[
            ("project.toml", &text),
            (
                "composites/rack.toml",
                "schema_version = 1\n[composite]\nname = \"rack\"\n[instances]\ndeck = { slot = { outputs = { l = {} } }, load = \"parts/one.signal\" }\n",
            ),
            ("parts/one.signal", "not read here"),
        ],
    );
    let found = signal_project::includes_to_open(&host);
    assert_eq!(
        found,
        [
            ("m".to_owned(), host.join("noisy")),
            ("rack.deck".to_owned(), host.join("parts/one.signal")),
        ]
    );
}
