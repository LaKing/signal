//! The protocol: versions, errors, levels and resources.

use std::fs;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use serde_json::json;

use super::mcp_common::{Mcp, fixture};
use super::{TOOLS, names};

// ---------------------------------------------------------------------------
// Conformance.

#[test]
fn initialize_negotiates_a_legacy_version_and_lists_the_tools() {
    let dir = fixture("sine", "conformance-legacy");
    let mut mcp = Mcp::start(&dir, &[]);
    // Before initialize and without `_meta`, a request is refused; ping works.
    let early = mcp.rpc("tools/list", json!({}));
    assert_eq!(early["error"]["code"], -32600, "{early}");
    assert_eq!(mcp.rpc("ping", json!({}))["result"], json!({}));
    for (asked, answered) in [
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("2024-11-05", "2025-11-25"),
        ("1900-01-01", "2025-11-25"),
    ] {
        let init = mcp.rpc(
            "initialize",
            json!({"protocolVersion": asked, "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
        );
        assert_eq!(init["result"]["protocolVersion"], answered, "{init}");
        assert_eq!(init["result"]["serverInfo"]["name"], "signal");
        assert!(init["result"]["capabilities"]["tools"].is_object());
    }
    mcp.notify("notifications/initialized", json!({}));
    let list = mcp.rpc("tools/list", json!({}));
    assert_eq!(
        names(&list),
        TOOLS,
        "every ADR 0029 §2 tool, in a fixed order"
    );
    assert!(list["result"].get("resultType").is_none(), "legacy results");
    for tool in list["result"]["tools"].as_array().unwrap() {
        assert!(!tool["description"].as_str().unwrap().is_empty());
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
    }
    assert_eq!(
        names(&mcp.rpc("tools/list", json!({}))),
        TOOLS,
        "the same again"
    );
    assert!(mcp.finish().success());
}

#[test]
fn the_current_revision_needs_no_handshake() {
    let dir = fixture("sine", "conformance-modern");
    let mut mcp = Mcp::start(&dir, &[]);
    let meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientInfo": {"name": "t", "version": "1"}, "io.modelcontextprotocol/clientCapabilities": {}});
    let discover = mcp.rpc("server/discover", json!({"_meta": meta}));
    assert_eq!(discover["result"]["resultType"], "complete");
    assert_eq!(
        discover["result"]["supportedVersions"],
        json!(["2026-07-28", "2025-11-25", "2025-06-18"])
    );
    let list = mcp.rpc("tools/list", json!({"_meta": meta}));
    assert_eq!(list["result"]["resultType"], "complete");
    assert_eq!(names(&list), TOOLS);
    let call = mcp.rpc(
        "tools/call",
        json!({"_meta": meta, "name": "stats", "arguments": {}}),
    );
    assert_eq!(call["result"]["resultType"], "complete");
    assert_eq!(call["result"]["isError"], false);
    let unsupported = mcp.rpc(
        "tools/list",
        json!({"_meta": {"io.modelcontextprotocol/protocolVersion": "1900-01-01"}}),
    );
    assert_eq!(unsupported["error"]["code"], -32022, "{unsupported}");
    assert_eq!(unsupported["error"]["data"]["requested"], "1900-01-01");
    assert_eq!(unsupported["error"]["data"]["supported"][0], "2026-07-28");
    assert!(mcp.finish().success());
}

#[test]
fn json_rpc_errors() {
    let dir = fixture("sine", "conformance-errors");
    let mut mcp = Mcp::started(&dir, &[]);
    mcp.write_line("{not json");
    assert_eq!(mcp.line()["error"]["code"], -32700);
    mcp.write_line("[1, 2]");
    assert_eq!(mcp.line()["error"]["code"], -32600);
    mcp.write_line(r#"{"id": 7, "method": "ping"}"#);
    let reply = mcp.line();
    assert_eq!(reply["error"]["code"], -32600, "no jsonrpc");
    assert_eq!(reply["id"], 7);
    let unknown = mcp.rpc("no/such", json!({}));
    assert_eq!(unknown["error"]["code"], -32601);
    // A notification gets no reply: the next line answers the next request.
    mcp.notify("notifications/cancelled", json!({"requestId": 1}));
    assert_eq!(mcp.rpc("ping", json!({}))["result"], json!({}));
    // An unknown tool, a missing name and arguments that are no object are
    // protocol errors; arguments the tool's schema refuses are a tool error.
    let tool = mcp.rpc(
        "tools/call",
        json!({"name": "no_such_tool", "arguments": {}}),
    );
    assert_eq!(tool["error"]["code"], -32602, "{tool}");
    assert!(
        tool["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no_such_tool")
    );
    let nameless = mcp.rpc("tools/call", json!({"arguments": {}}));
    assert_eq!(nameless["error"]["code"], -32602);
    let not_object = mcp.rpc("tools/call", json!({"name": "stats", "arguments": [1]}));
    assert_eq!(not_object["error"]["code"], -32602);
    for bad in [
        json!({"address": "/osc.freq"}),
        json!({"address": "/osc.freq", "value": "high"}),
        json!({"address": "/osc.freq", "value": 1, "extra": true}),
    ] {
        let message = mcp.refused("set_parameter", bad.clone());
        assert!(message.starts_with("invalid arguments"), "{bad}: {message}");
    }
    // `arguments` may be left out for a tool without parameters.
    let call = mcp.rpc("tools/call", json!({"name": "project_info"}));
    assert_eq!(call["result"]["isError"], false, "{call}");
    assert!(mcp.finish().success(), "stdin closed: it exits 0");
}

#[test]
fn read_only_exposes_only_inspect_observe_and_render() {
    let dir = fixture("sine", "read-only");
    let before = fs::read_to_string(dir.join("project.toml")).unwrap();
    let mut mcp = Mcp::started(&dir, &["--read-only"]);
    let list = mcp.rpc("tools/list", json!({}));
    assert_eq!(
        names(&list),
        [
            "project_info",
            "graph",
            "modules",
            "describe_instance",
            "read_file",
            "snapshot_list",
            "stats",
            "meter",
            "scope",
            "read_stream",
            "render",
        ]
    );
    for (name, arguments) in [
        (
            "set_parameter",
            json!({"address": "/osc.freq", "value": 220}),
        ),
        ("commit", json!({"address": "/osc.freq"})),
        (
            "write_file",
            json!({"file": "project.toml", "text": "", "base": null}),
        ),
        (
            "patch",
            json!({"ops": [{"op": "instance.remove", "name": "osc"}]}),
        ),
        ("check", json!({})),
        ("session_start", json!({})),
        ("snapshot_save", json!({"name": "a"})),
        ("snapshot_restore", json!({"name": "a"})),
        ("snapshot_delete", json!({"name": "a"})),
        ("snapshot_undo", json!({})),
        ("snapshot_move", json!({"name": "a", "to": 0})),
        ("snapshot_transition", json!({"ms": 100})),
        ("snapshot_exclude", json!({"address": "/osc.freq"})),
    ] {
        let refused = mcp.rpc("tools/call", json!({"name": name, "arguments": arguments}));
        assert_eq!(refused["error"]["code"], -32602, "{name}: {refused}");
    }
    assert_eq!(mcp.ok("project_info", json!({}))["readOnly"], true);
    let rendered = mcp.ok("render", json!({"seconds": 0.1}));
    assert!(fs::metadata(rendered["wav"].as_str().unwrap()).is_ok());
    assert!(mcp.finish().success());
    assert_eq!(
        fs::read_to_string(dir.join("project.toml")).unwrap(),
        before
    );
}

#[test]
fn help_names_the_client_configuration() {
    let output = Command::new(env!("CARGO_BIN_EXE_signal"))
        .args(["mcp", "--help"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    for wanted in [
        "claude mcp add signal -- <path>/signal mcp <project>",
        "--audio",
        "--max-gain",
        "--read-only",
        "--attach",
    ] {
        assert!(help.contains(wanted), "{wanted} in:\n{help}");
    }
}

// ---------------------------------------------------------------------------
// AC12/AC13, loopback: attached to a running `signal ui` (needs a TCP port;
// refused where no port can be bound).

#[test]
fn attach_to_a_running_signal_ui() {
    let dir = fixture("sine", "attach");
    let setup = dir.parent().unwrap().join("setup.toml");
    let mut ui = Command::new(env!("CARGO_BIN_EXE_signal"))
        .arg("--setup")
        .arg(&setup)
        .args(["ui", "--driver", "null", "--seconds", "60"])
        .arg(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(ui.stderr.take().unwrap());
    let mut url = None;
    let mut line = String::new();
    while url.is_none() && stderr.read_line(&mut line).unwrap() > 0 {
        url = line
            .trim()
            .strip_prefix("signal: ui at ")
            .map(str::to_owned);
        line.clear();
    }
    let url = url.expect("signal ui's URL on stderr");
    let mut mcp = Mcp::started(&dir, &["--attach", &url]);
    let names = names(&mcp.rpc("tools/list", json!({})));
    assert!(
        !names.contains(&"session_start".to_owned()),
        "no sessions attached"
    );
    let info = mcp.ok("project_info", json!({}));
    assert_eq!(info["mode"], "attached");
    assert_eq!(info["project"], "sine");
    mcp.ok(
        "set_parameter",
        json!({"address": "/osc.freq", "value": 330}),
    );
    mcp.ok("commit", json!({"address": "/osc.freq"}));
    assert!(mcp.file("project.toml").contains("freq = 330"));
    let gain = mcp.refused("set_parameter", json!({"address": "/out.gain", "value": 1}));
    assert!(gain.contains("--max-gain"), "{gain}");
    assert!(mcp.finish().success());
    let _ = ui.kill();
    let _ = ui.wait();

    // Another folder than the one the server plays is refused.
    let other = fixture("sine", "attach-other");
    let output = Command::new(env!("CARGO_BIN_EXE_signal"))
        .args(["mcp", "--attach", "ws://192.168.0.1:1/#token=x"])
        .arg(&other)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!output.status.success(), "loopback only");
    assert!(String::from_utf8_lossy(&output.stderr).contains("this machine only"));
}

/// review M2, L7: resources are the project's own text files, panels and
/// positions included, never a link nor a file in a linked folder (as
/// read_file refuses them).
#[test]
fn resources_are_the_project_s_own_files() {
    let dir = fixture("sine", "resources-links");
    let outside = dir.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.toml"), "secret = \"hunter2\"\n").unwrap();
    fs::create_dir_all(dir.join("ui")).unwrap();
    fs::write(dir.join("ui/main.html"), "<signal-panel></signal-panel>\n").unwrap();
    fs::write(dir.join("ui/schematic.toml"), "[positions]\n").unwrap();
    let mut mcp = Mcp::started(&dir, &[]);
    // Links made while it plays (the project would not load with them).
    fs::create_dir_all(dir.join("composites")).unwrap();
    std::os::unix::fs::symlink(
        outside.join("secret.toml"),
        dir.join("composites/evil.toml"),
    )
    .unwrap();
    std::os::unix::fs::symlink(outside.join("secret.toml"), dir.join("ui/evil.html")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("patterns")).unwrap();
    let list = mcp.rpc("resources/list", json!({}));
    let uris: Vec<&str> = list["result"]["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["uri"].as_str())
        .collect();
    for uri in [
        "signal://project/project.toml",
        "signal://project/ui/main.html",
        "signal://project/ui/schematic.toml",
    ] {
        assert!(uris.contains(&uri), "{uri}: {uris:?}");
    }
    for uri in &uris {
        assert!(!uri.contains("evil") && !uri.contains("secret"), "{uris:?}");
    }
    let panel = mcp.rpc(
        "resources/read",
        json!({"uri": "signal://project/ui/main.html"}),
    );
    assert_eq!(panel["result"]["contents"][0]["mimeType"], "text/html");
    for uri in [
        "signal://project/composites/evil.toml",
        "signal://project/ui/evil.html",
        "signal://project/patterns/secret.toml",
        "signal://project/../outside/secret.toml",
    ] {
        let read = mcp.rpc("resources/read", json!({"uri": uri}));
        assert_eq!(read["error"]["code"], -32002, "{uri}: {read}");
    }
    assert!(mcp.finish().success());
}

/// review L5: an observation that receives nothing is an error, not an
/// empty success.
#[test]
fn an_observation_without_data_is_an_error() {
    let mut mcp = Mcp::started(&fixture("sine", "no-data"), &[]);
    mcp.ok("transport", json!({"action": "stop"}));
    let meter = mcp.refused("meter", json!({"window_ms": 100}));
    assert!(meter.contains("no data arrived"), "{meter}");
    mcp.ok("transport", json!({"action": "start"}));
    mcp.ok("meter", json!({"window_ms": 100}));
    assert!(mcp.finish().success());
}
