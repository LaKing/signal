use std::path::Path;

use serde_json::{Value, json};
use signal_ui::panel_write::sha256_hex;

use super::guards::{Bounds, plays, within};
use super::{MAX_RESULT, MAX_RESULT_TEXT, capped};

/// ADR 0043 (review of c89253a): a value between a control's values is
/// snapped as its modules read it: a tie upward, and for a control
/// `describe` marks `snap = "positive"`, anything above 0 on.
#[test]
fn within_snaps_as_the_modules_read() {
    let shape = Bounds::of(&json!({"min": 0, "max": 3, "values": [
        {"value": 0, "label": "sine"}, {"value": 1, "label": "saw"},
        {"value": 2, "label": "square"}, {"value": 3, "label": "triangle"}]}));
    assert_eq!(within(0.5, &shape), 1.0);
    assert_eq!(within(1.49, &shape), 1.0);
    assert_eq!(within(9.0, &shape), 3.0);
    let gate = Bounds::of(&json!({"min": 0, "max": 1, "snap": "positive", "values": [
        {"value": 0, "label": "off"}, {"value": 1, "label": "on"}]}));
    assert_eq!(within(0.3, &gate), 1.0);
    assert_eq!(within(0.0, &gate), 0.0);
}

/// review L4: a result over the limit keeps its small fields, replaces
/// the large ones, says so, and is not repeated as text.
#[test]
fn large_results_are_capped() {
    let small = json!({"a": 1, "b": "two"});
    let (kept, text) = capped("graph", small.clone());
    assert_eq!(kept, small);
    assert_eq!(text, Some(small.to_string()));
    let big: Vec<Value> = (0..40_000)
        .map(|i| json!({"address": format!("/voice{i}"), "x": i}))
        .collect();
    let (kept, text) = capped("graph", json!({"project": "p", "top": big}));
    assert!(text.is_none(), "a large result is not repeated as text");
    assert!(kept.to_string().len() <= MAX_RESULT);
    assert_eq!(kept["truncated"], true);
    assert_eq!(kept["project"], "p");
    assert_eq!(kept["top"]["omitted"], true);
    assert_eq!(kept["top"]["items"], 40_000);
    assert!(kept["guidance"].as_str().unwrap().contains("level"));
    // Between the two limits: whole, but not repeated as text.
    let middle: Vec<Value> = (0..2_000).map(|i| json!(i)).collect();
    let (kept, text) = capped("stats", json!({"m": middle}));
    assert!(kept.get("truncated").is_none());
    assert!(text.is_some() == (kept.to_string().len() <= MAX_RESULT_TEXT));
}

/// review M5: a graph of another folder is not this project's.
#[test]
fn the_project_is_the_one_played() {
    let dir = Path::new("/projects/a");
    let id = sha256_hex(dir.as_os_str().as_encoded_bytes());
    assert!(plays(dir, &json!({"projectId": id})));
    assert!(!plays(Path::new("/projects/b"), &json!({"projectId": id})));
    assert!(!plays(dir, &json!({})));
}
