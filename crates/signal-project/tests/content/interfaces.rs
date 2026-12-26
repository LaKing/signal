//! Interfaces, templates and what a slot matches.

use std::fs;

use signal_core::PortAddress;
use signal_project::{Project, Role, Severity};

use super::{DECK, has, load, plan, problems, registry, scratch, voice_host, write};

/// ADR 0037 test 3: `from`, `remove` and retyping entries resolve as
/// specified; a `remove` of an unknown name and a name both removed and
/// declared are errors, located.
#[test]
fn interfaces_resolve_from_templates() {
    let retyped = r#"{ slot = { from = "lib.voice", remove = ["velocity"], inputs = { gate = "trigger" }, outputs = { aux = "audio" } }, load = "voice" }"#;
    let project = load(&voice_host("if-retype", retyped, &[]));
    let planned = project.plan(&registry()).unwrap();
    let interface = &planned.slots[0].interface;
    let ports: Vec<(&str, Role, signal_core::PortKind)> = interface
        .ports
        .iter()
        .map(|p| (p.name.as_str(), p.role, p.kind))
        .collect();
    use signal_core::PortKind::{Audio, Frequency, Trigger};
    assert_eq!(
        ports,
        [
            ("gate", Role::Input, Trigger),
            ("hz", Role::Input, Frequency),
            ("out", Role::Output, Audio),
            ("aux", Role::Output, Audio),
        ]
    );
    // `gate` retyped to a trigger: the content's gate input is a generic
    // port, so no kind warning; `aux` matches nothing.
    let aux = planned.slots[0]
        .matches
        .iter()
        .find(|m| m.port == "aux")
        .unwrap();
    assert!(aux.content.is_none());

    let unknown = r#"{ slot = { from = "lib.voice", remove = ["nope"] }, load = "voice" }"#;
    let found = problems(&voice_host("if-unknown", unknown, &[]));
    assert!(
        has(
            &found,
            &[
                "project.toml:8:",
                "`nope` is not a port or parameter of the interface `lib.voice`"
            ]
        ),
        "{found:#?}"
    );
    let both = r#"{ slot = { from = "lib.voice", remove = ["gate"], inputs = { gate = "gate" } }, load = "voice" }"#;
    let found = problems(&voice_host("if-both", both, &[]));
    assert!(
        has(
            &found,
            &["project.toml:8:", "`gate` is both removed and declared"]
        ),
        "{found:#?}"
    );
    let missing = r#"{ slot = "lib.nope" }"#;
    let found = problems(&voice_host("if-missing", missing, &[]));
    assert!(
        has(
            &found,
            &["unknown library interface `lib.nope`", "lib.deck"]
        ),
        "{found:#?}"
    );
    let reserved = r#"{ slot = { inputs = { remove = "gate" } } }"#;
    let found = problems(&voice_host("if-reserved", reserved, &[]));
    assert!(has(&found, &["`remove` is reserved"]), "{found:#?}");
}

/// ADR 0037 test 3: matching by exact name, `map` renames and `false`,
/// mono to stereo fan-out; the errors (direction, shape, rate, unknown
/// `map` key or value, two inputs onto one) and warnings (kind, nothing
/// matched, the "did you mean"), each located.
#[test]
fn matching_diagnostics() {
    // Mono to stereo: both outputs map to `out`.
    let stereo = r#"{ slot = "lib.instrument", load = "voice", map = { l = "out", r = "out" } }"#;
    let dir = voice_host("match-stereo", stereo, &[]);
    let text = fs::read_to_string(dir.join("project.toml"))
        .unwrap()
        .replace(
            "from = \"synth.out\", to = \"out.l\"",
            "from = \"synth.l\", to = \"out.l\"",
        )
        .replace(
            "from = \"synth.out\", to = \"out.r\"",
            "from = \"synth.r\", to = \"out.r\"",
        );
    fs::write(dir.join("project.toml"), text).unwrap();
    let planned = plan(&dir);
    let sources = |port: &str| {
        planned.sources[&port.parse::<PortAddress>().unwrap()]
            .iter()
            .map(|s| s.from.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(sources("/out.l"), ["/synth/vol.out"]);
    assert_eq!(sources("/out.r"), ["/synth/vol.out"]);

    let cases: [(&str, &[&str]); 7] = [
        (
            r#"{ slot = { inputs = { out = "audio" }, outputs = { hz = "audio" } }, load = "voice" }"#,
            &[
                "project.toml:8:",
                "`voice`'s `out` is an output; the slot's interface declares `out` an input",
            ],
        ),
        (
            r#"{ slot = { inputs = { hz = { shape = { vector = 2 } } } }, load = "voice" }"#,
            &[
                "project.toml:8:",
                "`voice` input `hz` is a signal; the slot's interface declares `hz` a vector of 2",
            ],
        ),
        (
            r#"{ slot = { inputs = { hz = { rate = 64 } } }, load = "voice" }"#,
            &[
                "project.toml:8:",
                "runs at rate divisor 1; the slot's interface declares `hz` at 64",
            ],
        ),
        (
            r#"{ slot = "lib.voice", load = "voice", map = { nope = "hz" } }"#,
            &[
                "project.toml:8:",
                "`map` key `nope` is not a port or parameter",
            ],
        ),
        (
            r#"{ slot = "lib.voice", load = "voice", map = { velocity = "nope" } }"#,
            &[
                "project.toml:8:",
                "`map` value `nope`: `voice` has no port or parameter `nope`",
            ],
        ),
        (
            r#"{ slot = "lib.voice", load = "voice", map = { velocity = "gate" } }"#,
            &[
                "project.toml:8:",
                "`gate` and `velocity` both match `voice`'s `gate`",
            ],
        ),
        (
            r#"{ slot = { inputs = { hz = "generic", gate = "gate" }, outputs = { out = "audio" } }, load = "std.audio_tap" }"#,
            &[
                "project.toml:8:",
                "warning",
                "`std.audio_tap` matches none of the slot's ports",
            ],
        ),
    ];
    for (i, (entry, expected)) in cases.iter().enumerate() {
        let found = problems(&voice_host(&format!("match-{i}"), entry, &[]));
        assert!(has(&found, expected), "{entry}: {found:#?}");
    }

    // A kind mismatch is a warning; the plan builds.
    let kind = r#"{ slot = { from = "lib.voice", outputs = { out = "gate" } }, load = "voice" }"#;
    let found = problems(&voice_host("match-kind", kind, &[]));
    assert!(
        has(
            &found,
            &[
                "project.toml:8:",
                "warning",
                "kind mismatch: `voice`'s `out` is audio; the slot's interface declares `out` gate"
            ]
        ),
        "{found:#?}"
    );
    // A wired slot port unmatched beside an unmatched content port of its
    // kind and direction: did you mean a `map`?
    let mean = r#"{ slot = { inputs = { pitch = "frequency", gate = "gate" }, outputs = { out = "audio" } }, load = "voice" }"#;
    let dir = voice_host("match-mean", mean, &[]);
    let text = fs::read_to_string(dir.join("project.toml"))
        .unwrap()
        .replace("to = \"synth.hz\"", "to = \"synth.pitch\"");
    fs::write(dir.join("project.toml"), text).unwrap();
    let found = problems(&dir);
    let warning = found.iter().find(|p| p.contains("did you mean")).cloned();
    assert!(
        warning
            .as_deref()
            .is_some_and(|w| w.contains("map = { pitch = \"") && w.contains("warning")),
        "{found:#?}"
    );
    // A value on the slot that is no interface parameter is an error.
    let value = r#"{ slot = "lib.voice", load = "voice", level = 2 }"#;
    let found = problems(&voice_host("match-value", value, &[]));
    assert!(
        has(
            &found,
            &[
                "project.toml:8:",
                "`level` is not a parameter of the slot's interface"
            ]
        ),
        "{found:#?}"
    );
}

/// ADR 0037 §2: the reserved keys and their misuse are refused when the
/// file is read.
#[test]
fn slot_and_project_keys_are_checked() {
    let cases: [(&str, &str); 5] = [
        (
            r#"{ module = "voice", slot = "lib.voice" }"#,
            "exactly one of `module`, `project`, `slot` and `device`",
        ),
        (
            r#"{ module = "voice", load = "voice" }"#,
            "`load` is a slot's key",
        ),
        (
            r#"{ module = "voice", seed = 1 }"#,
            "`seed` applies to an included project or a slot",
        ),
        (
            r#"{ slot = "lib.voice", seed = 1 }"#,
            "`seed` is a seed scope; this slot holds nothing",
        ),
        (
            r#"{ slot = "lib.voice", load = "voice", gpu = "0" }"#,
            "`gpu` belongs on a primitive module instance",
        ),
    ];
    for (i, (entry, expected)) in cases.iter().enumerate() {
        let found = problems(&voice_host(&format!("keys-{i}"), entry, &[]));
        assert!(
            has(&found, &["project.toml:8:", expected]),
            "{entry}: {found:#?}"
        );
    }
    // In memory there is no folder to include from.
    let files = vec![signal_project::SourceFile {
        path: "project.toml".to_owned(),
        text:
            "schema_version = 1\n[project]\nname = \"x\"\n[instances]\nm = { project = \"../m\" }\n"
                .to_owned(),
    }];
    let found = Project::from_sources(files).err().unwrap();
    assert!(
        found[0].message.contains("cannot include another"),
        "{found:#?}"
    );
    assert_eq!(found[0].severity, Severity::Error);
}

/// ADR 0037 §3, test 7: the library templates read, with the ports the ADR
/// gives them.
#[test]
fn the_library_templates_read() {
    for (name, expected) in [
        ("voice", &["gate", "hz", "velocity", "out"][..]),
        ("instrument", &["gate", "hz", "velocity", "l", "r"][..]),
        (
            "deck",
            &["jump", "position", "running", "tempo", "l", "r", "release"][..],
        ),
    ] {
        let dir = scratch(&format!("lib-{name}"));
        let host = format!(
            "schema_version = 1\n[project]\nname = \"x\"\n[instances]\ns = {{ slot = \"lib.{name}\" }}\nout = {{ module = \"std.audio_out\" }}\n"
        );
        write(&dir, &[("project.toml", &host)]);
        let planned = load(&dir).plan(&registry()).unwrap();
        let ports: Vec<&str> = planned.slots[0]
            .interface
            .ports
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(ports, expected, "lib.{name}");
    }
    let dir = scratch("template-file");
    write(
        &dir,
        &[
            (
                "project.toml",
                "schema_version = 1\n[project]\nname = \"x\"\n[instances]\ns = { slot = \"deck\" }\nout = { module = \"std.audio_out\" }\n",
            ),
            ("interfaces/deck.toml", DECK),
            (
                "interfaces/bad.toml",
                "schema_version = 1\n[interface]\nname = \"good\"\n",
            ),
        ],
    );
    let found = problems(&dir);
    assert!(
        has(
            &found,
            &[
                "interfaces/bad.toml:3:",
                "interface `good` must be defined in interfaces/good.toml"
            ]
        ),
        "{found:#?}"
    );
}
