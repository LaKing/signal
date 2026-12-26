//! Types that disagree, refused at their wire.

use std::fs;
use std::path::PathBuf;

use signal_project::{Field, Project};

use super::{OUT, THRU, TICKS, dump, errors, has, host, line, planned, port, registry};

/// Test 3: host events into an auto input whose content takes a signal,
/// and a content's events into a host signal input: errors at the wires,
/// naming the slot's port, how it is typed and the other end.
#[test]
fn conflicts_are_errors_at_the_wire() {
    let text = host(
        "e = { module = \"std.edge\" }\nfx = { slot = { inputs = { x = {} } }, load = \"thru\" }",
        &[("e.rise", "fx.x")],
    );
    let found = errors(&text, &[("composites/thru.toml", THRU)]);
    assert_eq!(
        found,
        [format!(
            "project.toml:{}:3: error: /fx.x (auto, from /e.rise) is events; it reaches thru's x, a signal",
            line(&text, "fx.x")
        )]
    );
    let text = host(
        "fx = { slot = { outputs = { out = {} } }, load = \"ticks\" }\ng = { module = \"std.gain\" }",
        &[("fx.out", "g.in")],
    );
    let found = errors(&text, &[("composites/ticks.toml", TICKS)]);
    assert_eq!(
        found,
        [format!(
            "project.toml:{}:3: error: /fx.out (auto, from the content's out) is events; it reaches /g.in, a signal",
            line(&text, "g.in")
        )]
    );
}

/// Test 3, the `locate.rs` mapping: an error behind a slot nested in a
/// composite is located at the composite's wire as written and names the
/// slot by its level; one behind a project loaded into a slot is located at
/// the host's wire and names the content as `load` writes it (as the other
/// slot messages do).
#[test]
fn errors_behind_nested_and_project_content_are_located_at_the_wire() {
    let rack = "schema_version = 1\n[composite]\nname = \"rack\"\n[instances]\ne = { module = \"std.edge\" }\ninner = { slot = { inputs = { x = {} } }, load = \"thru\" }\n[wiring]\nconnections = [\n  { from = \"e.rise\", to = \"inner.x\" },\n]\n";
    let text = host("r = { module = \"rack\" }", &[]);
    let found = errors(
        &text,
        &[
            ("composites/rack.toml", rack),
            ("composites/thru.toml", THRU),
        ],
    );
    assert!(
        has(
            &found,
            &[
                &format!("composites/rack.toml:{}:3: error:", line(rack, "inner.x")),
                "rack/inner.x (auto, from rack/e.rise) is events; it reaches thru's x, a signal"
            ]
        ),
        "{found:#?}"
    );

    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("slot-auto-project");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("host")).unwrap();
    fs::create_dir_all(dir.join("deck")).unwrap();
    fs::write(
        dir.join("deck/project.toml"),
        "schema_version = 1\n[project]\nname = \"deck\"\n[instances]\ng = { module = \"std.gain\" }\nout = { module = \"std.audio_out\" }\n[wiring]\nconnections = [ { from = \"g.out\", to = \"out.l\" } ]\n[exports]\ninputs = { x = \"g.in\" }\n",
    )
    .unwrap();
    let text = host(
        "e = { module = \"std.edge\" }\ndeck = { slot = { inputs = { x = {} } }, load = \"../deck\" }",
        &[("e.rise", "deck.x")],
    );
    fs::write(dir.join("host/project.toml"), &text).unwrap();
    let found: Vec<String> = Project::load(&dir.join("host"))
        .unwrap()
        .plan(&registry())
        .err()
        .expect("refused")
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        found,
        [format!(
            "project.toml:{}:3: error: /deck.x (auto, from /e.rise) is events; it reaches ../deck's x, a signal",
            line(&text, "deck.x")
        )]
    );
}

/// A wire between two slot ports that disagree is one error, reported from
/// the input's side, whether the output is typed or auto.
#[test]
fn a_wire_between_two_slots_is_reported_once() {
    let text = host(
        "a = { slot = { outputs = { out = \"events\" } } }\nb = { slot = { inputs = { in = \"audio\" } } }",
        &[("a.out", "b.in")],
    );
    assert_eq!(
        errors(&text, &[]),
        [format!(
            "project.toml:{}:26: error: /b: `in` is declared a signal on the slot's interface; `a.out` is events",
            line(&text, "b.in")
        )]
    );
    // `a.out` is auto with its shape pinned: both its pinned check and
    // `b.in`'s typed one find the wire wrong; one error, `b.in`'s.
    let text = host(
        "a = { slot = { outputs = { out = { auto = true, shape = \"events\" } } } }\nb = { slot = { inputs = { in = \"audio\" } } }",
        &[("a.out", "b.in")],
    );
    let found = errors(&text, &[]);
    assert_eq!(
        found,
        [format!(
            "project.toml:{}:26: error: /b: `in` is declared a signal on the slot's interface; `a.out` is events",
            line(&text, "b.in")
        )],
        "{found:#?}"
    );
}

/// Test 3: the known host ends of an empty slot's auto port that disagree
/// with its defining end are errors at their wires; open ones are not.
#[test]
fn disagreeing_ends_of_an_empty_slot_are_errors() {
    let text = host(
        "fx = { slot = { outputs = { out = {} } } }\na = { module = \"std.counter\" }\nb = { module = \"std.gain\" }\nc = { slot = { inputs = { in = {} } } }",
        &[
            ("fx.out", "a.reset"),
            ("fx.out", "b.in"),
            ("fx.out", "c.in"),
        ],
    );
    let found = errors(&text, &[]);
    assert_eq!(
        found,
        [format!(
            "project.toml:{}:12: error: `/fx.out` (auto) is events, from `/a.reset`; `/b.in` takes a signal",
            line(&text, "b.in")
        )]
    );
    let text = host(
        "fx = { slot = { inputs = { in = {} } } }\na = { module = \"std.edge\" }\nb = { module = \"std.const\" }",
        &[("a.rise", "fx.in"), ("b.out", "fx.in")],
    );
    let found = errors(&text, &[]);
    assert!(
        has(
            &found,
            &[
                &format!("project.toml:{}:", line(&text, "b.out")),
                "`/fx.in` (auto) is events, from `/a.rise`; `/b.out` sends a signal"
            ]
        ),
        "{found:#?}"
    );
}

/// Test 3: a rate that divides plans with the converter, byte-identically
/// to the explicit instance; one that does not, and events at another
/// rate, are `RateMismatch` at the wire, through the slot.
#[test]
fn rates_are_judged_at_the_wire() {
    let wires = [("s.out", "fx.in"), ("fx.out", "out.l")];
    let slot = host(
        &format!(
            "s = {{ module = \"test.slow\" }}\nfx = {{ slot = {{ inputs = {{ in = {{}} }}, outputs = {{ out = {{}} }} }}, load = \"std.gain\" }}\n{OUT}"
        ),
        &wires,
    );
    let explicit = host(
        &format!("s = {{ module = \"test.slow\" }}\nfx = {{ module = \"std.gain\" }}\n{OUT}"),
        &wires,
    );
    let (slot_planned, explicit_planned) = (planned(&slot, &[]), planned(&explicit, &[]));
    assert_eq!(dump(&slot_planned.plan), dump(&explicit_planned.plan));
    assert_eq!(port(&slot_planned, "/fx", "in").rate, 64);
    let warnings: Vec<String> = slot_planned
        .warnings
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(
        has(
            &warnings,
            &[
                &format!("project.toml:{}:", line(&slot, "fx.in")),
                "inserted converter"
            ]
        ),
        "{warnings:#?}"
    );

    let odd = slot.replace("load = \"std.gain\"", "load = \"test.slow48\"");
    let found = errors(&odd, &[]);
    assert!(
        has(
            &found,
            &[
                &format!("project.toml:{}:3: error:", line(&odd, "fx.in")),
                "/fx.in (auto, from /s.out) runs at rate divisor 64; it reaches test.slow48's in, at rate divisor 48: rate mismatch"
            ]
        ),
        "{found:#?}"
    );

    let events = host(
        "e = { module = \"test.slow_edge\" }\nfx = { slot = { inputs = { in = {} } }, load = \"std.counter\", map = { in = \"trigger\" } }",
        &[("e.rise", "fx.in")],
    );
    let found = errors(&events, &[]);
    assert!(
        has(
            &found,
            &[
                &format!("project.toml:{}:3: error:", line(&events, "fx.in")),
                "/fx.in (auto, from /e.rise) runs at rate divisor 2; it reaches std.counter's trigger, at rate divisor 1"
            ]
        ),
        "{found:#?}"
    );
}

/// Test 3: an end that contradicts a pinned field is an error at that
/// wire, not skipped; the field pinned on an auto port is checked against
/// the content as a typed port's is.
#[test]
fn pinned_fields_are_checked_as_before() {
    let text = host(
        "c = { module = \"std.const\" }\nfx = { slot = { inputs = { in = { auto = true, shape = \"events\" } } } }",
        &[("c.out", "fx.in")],
    );
    let found = errors(&text, &[]);
    assert_eq!(
        found,
        [format!(
            "project.toml:{}:26: error: /fx: `in` is declared events on the slot's interface; `c.out` is a signal",
            line(&text, "fx.in")
        )]
    );
    let text = host(
        "fx = { slot = { inputs = { in = { auto = true, rate = 4 } } }, load = \"std.gain\" }",
        &[],
    );
    let found = errors(&text, &[]);
    assert!(
        has(
            &found,
            &["`std.gain` `in` runs at rate divisor 1; the slot's interface declares `in` at 4"]
        ),
        "{found:#?}"
    );
    // A pinned kind warns; an inferred one does not.
    let text = host(
        &format!(
            "c = {{ module = \"std.const\" }}\nfx = {{ slot = {{ inputs = {{ in = {{ auto = true, kind = \"gate\" }}, side = {{}} }} }}, load = \"std.gain\" }}\n{OUT}"
        ),
        &[("c.out", "fx.side")],
    );
    let warnings: Vec<String> = planned(&text, &[])
        .warnings
        .iter()
        .map(ToString::to_string)
        .collect();
    assert!(
        has(
            &warnings,
            &["kind mismatch: `std.gain`'s `in` is audio; the slot's interface declares `in` gate"]
        ),
        "{warnings:#?}"
    );
    assert!(!has(&warnings, &["`side`"]), "{warnings:#?}");
}

/// Test 3: `auto = false`, `auto` on a parameter, a `voice` field on an
/// auto port (ADR 0045 §6) and a range of one number are errors
/// at the key. (An auto port in a library template is refused in
/// `patch/slot_tests.rs`, `only_project_templates_may_hold_auto_ports`, and
/// `crates/signal-lib/tests/library.rs`.)
#[test]
fn auto_is_refused_where_it_means_nothing() {
    let cases = [
        (
            "fx = { slot = { inputs = { in = { auto = false } } } }",
            "`auto` takes only `true`",
        ),
        (
            "fx = { slot = { parameters = { level = { auto = true } } } }",
            "unknown field `auto`",
        ),
        (
            "fx = { slot = { inputs = { in = { auto = true, voice = \"each\" } } } }",
            "a port with `voice` is typed, not auto",
        ),
        (
            "fx = { slot = { inputs = { in = { range = [1] } } } }",
            "`range` is `[min, max]`, or `[]` for none",
        ),
    ];
    for (entry, message) in cases {
        let text = host(entry, &[]);
        let found = errors(&text, &[]);
        assert!(
            has(&found, &["project.toml:5:", message]),
            "{entry}: {found:#?}"
        );
    }
    // `unit = ""` and `range = []` pin none, and are typed fields elsewhere.
    let text = host(
        "fx = { slot = { inputs = { a = { auto = true, unit = \"\", range = [] }, b = { unit = \"\", range = [] } } } }",
        &[],
    );
    let p = planned(&text, &[]);
    let a = port(&p, "/fx", "a");
    assert_eq!((&a.unit, a.range), (&None, None));
    assert!(a.pinned(Field::Unit) && a.pinned(Field::Range) && !a.pinned(Field::Shape));
    let b = port(&p, "/fx", "b");
    assert_eq!(
        (b.unit.as_deref(), b.range, &b.auto),
        (Some(""), None, &None)
    );
}
