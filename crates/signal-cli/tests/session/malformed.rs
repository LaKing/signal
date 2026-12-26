//! Sessions that do not read, each named with its place.

use std::fs;
use std::path::Path;

use super::{copy_tree, out_dir, recorded, signal, stderr, stdout_json};

/// What `signal replay` printed for a broken copy of a recorded session.
pub(super) struct Broken {
    code: Option<i32>,
    pub(super) stderr: String,
}

/// Copies the recorded session `dir` to `name`, breaks it with `change`, and
/// replays it.
pub(super) fn broken(dir: &Path, name: &str, change: impl FnOnce(&Path)) -> Broken {
    let copy = out_dir(&format!("ac4/{name}"));
    copy_tree(dir, &copy);
    change(&copy);
    let output = signal(&["replay", &copy.display().to_string(), "--frames", "10"]);
    let json = signal(&[
        "replay",
        &copy.display().to_string(),
        "--frames",
        "10",
        "--json",
    ]);
    assert_eq!(json.status.code(), Some(1), "{name}");
    let kind = stdout_json(&json)["error"]["kind"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(kind == "validation" || kind == "io", "{name}: {kind}");
    Broken {
        code: output.status.code(),
        stderr: stderr(&output),
    }
}

/// Rewrites `file` in `dir` with `change`.
pub(super) fn rewrite(dir: &Path, file: &str, change: impl FnOnce(String) -> String) {
    let path = dir.join(file);
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, change(text)).unwrap();
}

/// Replaces line `n` (from 1) of `text`.
fn replace_line(text: String, n: usize, line: &str) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines[n - 1] = line.to_owned();
    lines.join("\n") + "\n"
}

/// The line number (from 1) of the first line of `edits.jsonl` containing
/// `needle`.
fn line_of(dir: &Path, needle: &str) -> usize {
    fs::read_to_string(dir.join("edits.jsonl"))
        .unwrap()
        .lines()
        .position(|l| l.contains(needle))
        .unwrap()
        + 1
}

pub(super) fn assert_fails(result: Broken, located: &str, message: &str) {
    assert_eq!(result.code, Some(1), "{}", result.stderr);
    assert!(
        result
            .stderr
            .lines()
            .any(|l| l.contains(located) && l.contains(message)),
        "no line with `{located}` and `{message}` in:\n{}",
        result.stderr
    );
}

/// AC4: malformed sessions fail with the file and line, exit code 1.
#[test]
fn malformed_sessions_fail_with_located_errors() {
    let (_, dir) = recorded("ac4/recorded");
    let swap = line_of(&dir, r#""kind":"swap","version":1"#);
    let first_set = 1;
    let suspend_env = line_of(&dir, r#""kind":"suspend","address":"/env""#);
    let resume_env = line_of(&dir, r#""kind":"resume","address":"/env""#);
    let suspend_osc2 = line_of(&dir, r#""kind":"suspend","address":"/osc2""#);
    let lines = fs::read_to_string(dir.join("edits.jsonl"))
        .unwrap()
        .lines()
        .count();
    let edits = |dir: &Path, n: usize, line: &str| {
        let line = line.to_owned();
        rewrite(dir, "edits.jsonl", |t| replace_line(t, n, &line))
    };

    // Files and syntax.
    let result = broken(&dir, "missing", |d| {
        fs::remove_file(d.join("session.toml")).unwrap()
    });
    assert_fails(result, "session.toml", "No such file");
    let result = broken(&dir, "toml", |d| {
        rewrite(d, "session.toml", |t| replace_line(t, 3, "seed = = 3"))
    });
    assert_fails(result, "session.toml:3:", "error");
    let result = broken(&dir, "format", |d| {
        rewrite(d, "session.toml", |t| {
            t.replace("format_version = 1", "format_version = 2")
        })
    });
    assert_fails(result, "session.toml:1:18:", "unsupported format_version 2");
    let result = broken(&dir, "conversion", |d| {
        rewrite(d, "session.toml", |t| {
            t.replace("conversion = \"device\"", "conversion = \"loud\"")
        })
    });
    assert_fails(result, "session.toml:", "unknown conversion \"loud\"");
    let result = broken(&dir, "json", |d| edits(d, 2, r#"{"frame":200,"seq":2,"#));
    assert_fails(result, "edits.jsonl:2:", "EOF");
    let result = broken(&dir, "kind", |d| {
        edits(
            d,
            1,
            r#"{"frame":100,"seq":1,"kind":"poke","target":"/osc.freq"}"#,
        )
    });
    assert_fails(result, "edits.jsonl:1:", "unknown variant `poke`");
    let result = broken(&dir, "field", |d| {
        edits(
            d,
            1,
            r#"{"frame":100,"seq":1,"kind":"set","target":"/osc.freq","value":1,"extra":2}"#,
        )
    });
    assert_fails(result, "edits.jsonl:1:", "unknown field `extra`");

    // Order, seq and versions.
    let result = broken(&dir, "order", |d| {
        rewrite(d, "edits.jsonl", |t| {
            let mut lines: Vec<&str> = t.lines().collect();
            lines.swap(0, 1);
            lines.join("\n") + "\n"
        })
    });
    assert_fails(result, "edits.jsonl:2:", "does not come after");
    let result = broken(&dir, "seq", |d| {
        rewrite(d, "edits.jsonl", |t| {
            t.replacen(r#""seq":2,"#, r#""seq":1,"#, 1)
        })
    });
    assert_fails(result, "edits.jsonl:2:", "seq 1 is used twice");
    let result = broken(&dir, "version", |d| {
        rewrite(d, "edits.jsonl", |t| {
            t.replace(r#""version":1"#, r#""version":9"#)
        })
    });
    assert_fails(
        result,
        &format!("edits.jsonl:{swap}:"),
        "swap to version 9; the next version is 1",
    );

    // Project copies.
    let result = broken(&dir, "hash", |d| {
        rewrite(d, "projects/v1/project.toml", |t| t + "# changed\n")
    });
    assert_fails(result, "projects/v1/project.toml:1:1:", "FNV-1a 64");
    let result = broken(&dir, "project", |d| {
        rewrite(d, "projects/v1/project.toml", |t| {
            t.replace(
                "osc2 = { module = \"std.sine_osc\"",
                "osc2 = { module = \"std.nope\"",
            )
        })
    });
    assert_fails(result, "projects/v1/project.toml:12:", "std.nope");

    // Commands the engine would discard, judged against the plan running at
    // their frame.
    let set_at = |frame: u64, seq: u64, target: &str| {
        format!(r#"{{"frame":{frame},"seq":{seq},"kind":"set","target":"{target}","value":1}}"#)
    };
    let result = broken(&dir, "unknown-target", |d| {
        edits(d, first_set, &set_at(100, 1, "/missing.freq"))
    });
    assert_fails(
        result,
        "edits.jsonl:1:",
        "/missing.freq is not an event input or parameter of version 0 at frame 100",
    );
    let result = broken(&dir, "signal-input", |d| {
        edits(d, first_set, &set_at(100, 1, "/out.l"))
    });
    assert_fails(
        result,
        "edits.jsonl:1:",
        "/out.l is not an event input or parameter",
    );
    let result = broken(&dir, "before-added", |d| {
        edits(d, first_set, &set_at(100, 1, "/osc2.freq"))
    });
    assert_fails(
        result,
        "edits.jsonl:1:",
        "/osc2.freq is not an event input or parameter of version 0",
    );
    let result = broken(&dir, "after-removed", |d| {
        rewrite(d, "edits.jsonl", |t| {
            t + &set_at(2_900, 999, "/osc2.freq") + "\n"
        })
    });
    assert_fails(
        result,
        &format!("edits.jsonl:{}:", lines + 1),
        "/osc2.freq is not an event input or parameter of version 2",
    );
    let result = broken(&dir, "missing-instance", |d| {
        rewrite(d, "edits.jsonl", |t| {
            t.replace(
                r#""kind":"suspend","address":"/osc2""#,
                r#""kind":"suspend","address":"/nope""#,
            )
        })
    });
    assert_fails(
        result,
        &format!("edits.jsonl:{suspend_osc2}:"),
        "/nope is not an instance of version 1",
    );
    let result = broken(&dir, "double-suspend", |d| {
        rewrite(d, "edits.jsonl", |t| {
            t.replace(
                r#""kind":"resume","address":"/env""#,
                r#""kind":"suspend","address":"/env""#,
            )
        })
    });
    assert_fails(
        result,
        &format!("edits.jsonl:{resume_env}:"),
        "/env is already suspended",
    );
    let result = broken(&dir, "resume-running", |d| {
        rewrite(d, "edits.jsonl", |t| {
            t.replace(
                r#""kind":"suspend","address":"/env""#,
                r#""kind":"resume","address":"/env""#,
            )
        })
    });
    assert_fails(
        result,
        &format!("edits.jsonl:{suspend_env}:"),
        "/env is not suspended",
    );
    let result = broken(&dir, "two-edits", |d| {
        rewrite(d, "edits.jsonl", |t| {
            t.replace(r#"{"frame":2600,"#, r#"{"frame":2500,"#)
        })
    });
    assert_fails(
        result,
        &format!("edits.jsonl:{resume_env}:"),
        "already suspended or resumed at frame 2500",
    );

    // The audio sink.
    let result = broken(&dir, "no-sink", |d| {
        rewrite(d, "projects/v0/project.toml", |t| {
            t.replace("out = { module = \"std.audio_out\", gain = 0.5 }\n", "")
                .replace("  { from = \"osc.out\", to = \"out.l\" },\n", "")
                .replace("  { from = \"env.out\", to = \"out.r\" },\n", "")
        })
    });
    assert_fails(
        result,
        "projects/v0/project.toml:",
        "the project has no audio sink",
    );
    let result = broken(&dir, "two-sinks", |d| {
        rewrite(d, "projects/v0/project.toml", |t| {
            t.replace(
                "[wiring]",
                "out2 = { module = \"std.audio_out\" }\n\n[wiring]",
            )
        })
    });
    assert_fails(
        result,
        "projects/v0/project.toml:",
        "another output already plays role `main`",
    );
    let result = broken(&dir, "sink-renamed", |d| {
        rewrite(d, "projects/v1/project.toml", |t| {
            t.replace("out = {", "main = {")
                .replace("\"out.", "\"main.")
        })
    });
    assert_fails(
        result,
        "projects/v1/project.toml:",
        "the audio sink must stay /out with 2 inputs",
    );
}
