//! A slot's own panel part (ADR 0046): `ui/parts/<key>.html`, a panel
//! fragment whose bindings are relative to the slot, its **root**.
//!
//! - The file and its owner: `parts/<slot>.html` for a top-level slot,
//!   `parts/<composite>.<slot>.html` for a slot in a composite's file (one
//!   part for every instance of it); its `<signal-panel part="…">` names the
//!   slot as `inside_of` does (`synth`, `rack/fx`).
//! - Relative addresses: `.<name>` names a port or parameter of the slot's
//!   interface, `/<path>.<port>` a port inside its content; rooted at
//!   `/synth` they are `/synth.<name>` and `/synth/<path>.<port>`, the
//!   ordinary absolute addresses every other mechanism takes.
//! - The panel tree: a panel's `<signal-panel>` content read and written
//!   as the panel editor does (`ui/lib/panel-tree.js`, within
//!   `ui/lib/panel-whitelist.json`), so Group into slot can move controls
//!   from `ui/main.html` into a new part and write both canonically.
//! - Card ids (ADR 0032, `ui/app/lib/cards.js`) and `ui/windows.toml`'s
//!   card lists, rewritten when a card moves into a part (`<slot>:<id>`).
//!
//! Presentation only: nothing here reaches a plan (hard rule 3).

#[cfg(test)]
use crate::bindings::panel_content;
use crate::bindings::{PANEL_ELEMENT, elements};

mod cards;
mod content;
mod group;
mod tree;

#[cfg(test)]
use cards::cards_of;
pub use cards::{
    card_ids, host_card_ids, rename_cards, slot_card, slot_card_id, slug, window_card_ids,
    with_content,
};
pub use content::{controls_on, rooted_controls, without_controls};
pub use group::{Grouped, Ungrouped, group_content, make_content, ungroup_cards, ungroup_content};
pub use tree::{Kind, Node, controls, parse, serialize};

/// The folder of the parts, under `ui/`.
pub const PARTS_DIR: &str = "parts";

/// Whether `name` is a name of the project format: `[a-z][a-z0-9_]*`.
fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Whether `key` is a part's key: `<slot>` or `<composite>.<slot>`.
pub fn valid_key(key: &str) -> bool {
    match key.split_once('.') {
        Some((composite, slot)) => valid_name(composite) && valid_name(slot),
        None => valid_name(key),
    }
}

/// ADR 0046 §9: the folder of the project templates' parts, under `ui/`.
pub const TEMPLATES_DIR: &str = "interfaces";

/// The project interface template of a template part file named relative
/// to `ui/` (`interfaces/voice.html` → `voice`).
pub fn template_of(file: &str) -> Option<&str> {
    let name = file
        .strip_prefix("interfaces/")
        .and_then(|f| f.strip_suffix(".html"))?;
    valid_name(name).then_some(name)
}

/// The template part's file relative to `ui/`.
pub fn template_file(name: &str) -> String {
    format!("{TEMPLATES_DIR}/{name}.html")
}

/// What a template part's `<signal-panel part>` names: `interface:voice`.
pub fn template_marker(name: &str) -> String {
    format!("interface:{name}")
}

/// A new template part file, as [`part_text`] for a slot's.
pub fn template_part_text(name: &str, content: &str) -> String {
    let marker = template_marker(name);
    format!(
        "<!-- The part of interface template `{name}` (ADR 0046 §9): every slot from it shows it unless it has its own; it binds only the template's names (.<name>). -->\n\
<{PANEL_ELEMENT} part=\"{marker}\">{content}</{PANEL_ELEMENT}>\n"
    )
}

/// The key of a part file named relative to `ui/` (`parts/synth.html`).
pub fn key_of(file: &str) -> Option<&str> {
    let key = file
        .strip_prefix("parts/")
        .and_then(|f| f.strip_suffix(".html"))?;
    valid_key(key).then_some(key)
}

/// The part's file relative to `ui/`.
pub fn file_of(key: &str) -> String {
    format!("{PARTS_DIR}/{key}.html")
}

/// The owner a part's `<signal-panel part>` names: `synth`, `rack/fx`.
pub fn marker(key: &str) -> String {
    key.replacen('.', "/", 1)
}

/// The slot of a part as a slot resolution names it: `/synth` at the top
/// level, `rack/fx` in a composite's file.
pub fn slot_of(key: &str) -> String {
    match key.split_once('.') {
        Some((composite, slot)) => format!("{composite}/{slot}"),
        None => format!("/{key}"),
    }
}

/// A new part file: a comment naming it and its `<signal-panel part>`
/// holding `content` (a canonical panel content, `\n…\n`).
pub fn part_text(key: &str, content: &str) -> String {
    let slot = marker(key);
    format!(
        "<!-- The part of slot `{slot}` (ADR 0046): its own cards, bound inside the slot (.<name>: its interface; /<path>.<port>: inside its content). -->\n\
<{PANEL_ELEMENT} part=\"{slot}\">{content}</{PANEL_ELEMENT}>\n"
    )
}

/// The `part` attribute of `text`'s `<signal-panel>`, with its offset
/// (`None`: no panel element, or no such attribute).
pub fn marker_in(text: &str) -> Option<(String, usize)> {
    let panel = elements(text)
        .into_iter()
        .find(|e| e.name == PANEL_ELEMENT)?;
    let attribute = panel.attribute("part")?;
    Some(
        attribute
            .value
            .clone()
            .unwrap_or_else(|| (String::new(), panel.offset)),
    )
}

/// `address` as written in a part, rooted at `root` (`/synth`, `/rack1/fx`):
/// `.<name>` → `<root>.<name>`, `/<path>.<port>` → `<root>/<path>.<port>`.
/// Anything else lies outside the slot, which a part cannot name.
pub fn root_address(address: &str, root: &str) -> Result<String, String> {
    let outside = || {
        format!(
            "`{address}` is not inside the slot: a part binds `.<name>` (the slot's interface) or `/<path>.<port>` (inside its content); bind it from the host's panel"
        )
    };
    if let Some(name) = address.strip_prefix('.') {
        if !valid_name(name) {
            return Err(outside());
        }
        return Ok(format!("{root}.{name}"));
    }
    if let Some(inner) = address.strip_prefix('/') {
        let (path, port) = inner.rsplit_once('.').ok_or_else(outside)?;
        if port.is_empty() || path.split('/').any(|s| !valid_name(s)) {
            return Err(outside());
        }
        return Ok(format!("{root}{address}"));
    }
    Err(outside())
}

/// The inverse of [`root_address`] for the slot `root` (`/synth`): an
/// absolute address in the slot as a part writes it (`/synth.cutoff` →
/// `.cutoff`, `/synth/vcf.cutoff` → `/vcf.cutoff`), `None` outside it.
pub fn relative_address(address: &str, root: &str) -> Option<String> {
    let rest = address.strip_prefix(root)?;
    if let Some(name) = rest.strip_prefix('.') {
        return valid_name(name).then(|| format!(".{name}"));
    }
    let inner = rest.strip_prefix('/')?;
    let (path, port) = inner.rsplit_once('.')?;
    (!port.is_empty() && path.split('/').all(valid_name)).then(|| rest.to_owned())
}

/// The addresses of a `bind` attribute value, as the controls read it.
pub fn bind_list(bind: &str) -> Vec<&str> {
    bind.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .collect()
}

/// ADR 0046 §8: the ports and parameters of instance `name` of a level
/// that the host panels in `ui` bind (in any binding attribute, `bind` or
/// `*-bind`), through each of the level's instance
/// paths `paths` (`""` for the top level), by name, in file and source
/// order (`slot.group` puts them into the interface).
pub fn bound_on(ui: &std::path::Path, paths: &[String], name: &str) -> Vec<String> {
    let prefixes: Vec<String> = paths.iter().map(|p| format!("{p}/{name}")).collect();
    let mut found: Vec<String> = Vec::new();
    for address in crate::bindings::bound_addresses(ui, &prefixes) {
        for prefix in &prefixes {
            if let Some(port) = address
                .strip_prefix(prefix.as_str())
                .and_then(|r| r.strip_prefix('.'))
                && valid_name(port)
                && !found.iter().any(|f| f == port)
            {
                found.push(port.to_owned());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests;
