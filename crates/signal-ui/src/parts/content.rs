//! The controls of a panel: those on an instance, without them, or rooted
//! elsewhere.

use super::cards::with_content;
use super::group::filtered;
use super::tree::{Node, controls, parse, serialize};
use super::{bind_list, root_address};
use crate::bindings::{PANEL_ELEMENT, elements, panel_content};

// A part's controls on its slot's interface (ADR 0046 §7).

/// The controls of part `text` that bind `.<name>` of a name of `names`:
/// how each is shown (its label, else its tag and bind).
pub fn controls_on(text: &str, names: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for element in elements(text) {
        if element.name == PANEL_ELEMENT {
            continue;
        }
        let hit = element.addresses().iter().any(|(a, _)| {
            a.strip_prefix('.')
                .is_some_and(|n| names.iter().any(|m| m == n))
        });
        if hit {
            let label = element
                .attribute("label")
                .and_then(|a| a.value.as_ref())
                .map(|(v, _)| v.clone())
                .filter(|v| !v.is_empty());
            let bind = element
                .attribute("bind")
                .and_then(|a| a.value.as_ref())
                .map(|(v, _)| v.clone())
                .unwrap_or_default();
            found.push(label.unwrap_or_else(|| format!("<{}> {bind}", element.name)));
        }
    }
    found
}

/// Part `text` without its controls on `.<name>` of `names` (empty rows
/// and groups dropped), its content written canonically; `None` when it
/// has none, `Err` when its content is not one the editor writes.
pub fn without_controls(text: &str, names: &[String]) -> Result<Option<String>, String> {
    let (start, end) = panel_content(text)?;
    let nodes = parse(text.get(start..end).unwrap_or(""))?;
    let hit = |node: &Node| {
        node.attribute("bind").is_some_and(|b| {
            bind_list(b).iter().any(|a| {
                a.strip_prefix('.')
                    .is_some_and(|n| names.iter().any(|m| m == n))
            })
        })
    };
    let all = controls(&nodes);
    let drop: Vec<usize> = all
        .iter()
        .enumerate()
        .filter(|(_, c)| hit(c))
        .map(|(i, _)| i)
        .collect();
    if drop.is_empty() {
        return Ok(None);
    }
    let mut next = 0;
    let kept: Vec<Node> = nodes
        .iter()
        .filter_map(|n| filtered(n, &|i| !drop.contains(&i), &mut next))
        .collect();
    Ok(with_content(text, &serialize(&kept)))
}

/// A part's controls as `graph` and `describe` give them (ADR 0046 §6,
/// §11), rooted at `root`: `{tag, label, bind (as written), binds (the
/// rooted addresses; an address that cannot be rooted is left out),
/// attributes}` in source order.
pub fn rooted_controls(text: &str, root: &str) -> Vec<serde_json::Value> {
    let mut list = Vec::new();
    for element in elements(text) {
        if element.name == PANEL_ELEMENT {
            continue;
        }
        let value = |name: &str| {
            element
                .attribute(name)
                .and_then(|a| a.value.as_ref())
                .map(|(v, _)| v.clone())
        };
        let bind = value("bind").unwrap_or_default();
        let binds: Vec<String> = bind_list(&bind)
            .iter()
            .filter_map(|a| root_address(a, root).ok())
            .collect();
        let attributes: serde_json::Map<String, serde_json::Value> = element
            .attributes
            .iter()
            .map(|a| {
                (
                    a.name.clone(),
                    serde_json::json!(a.value.as_ref().map_or("", |(v, _)| v.as_str())),
                )
            })
            .collect();
        list.push(serde_json::json!({
            "tag": element.name,
            "label": value("label"),
            "bind": bind,
            "binds": binds,
            "attributes": attributes,
        }));
    }
    list
}
