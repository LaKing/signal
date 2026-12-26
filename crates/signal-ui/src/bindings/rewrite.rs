//! Bindings renamed with what they name, and the names a panel holds.

use std::path::Path;

use super::panel_files;
use super::scan::elements;

/// ADR 0037 §2: `text` (a panel) with every bound address ([`Element::bound`](crate::bindings::Element::bound)) equal to an old
/// address of `renames` (`/fx.x` → `/fx.input`, a slot port renamed)
/// rewritten to its new one, where the source spells it as it reads (an
/// address written with character references is left alone); `None` when
/// nothing changes. Every other byte stays.
pub fn rewrite_bindings(text: &str, renames: &[(String, String)]) -> Option<String> {
    // In order: a rename of a rename (`x` → `z`, then `z` → `w`, or back)
    // takes the address where the one before left it.
    let mut out = text.to_owned();
    let mut changed = false;
    for (old, new) in renames {
        if let Some(next) = rewrite_one(&out, old, new) {
            out = next;
            changed = true;
        }
    }
    changed.then_some(out)
}

/// `text` with every bound address equal to `old` spelt `new`.
fn rewrite_one(text: &str, old: &str, new: &str) -> Option<String> {
    let mut edits: Vec<(usize, usize)> = Vec::new();
    for element in elements(text) {
        for (address, offset) in element.bound() {
            if address == old && text.get(offset..offset + address.len()) == Some(address) {
                edits.push((offset, offset + address.len()));
            }
        }
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_unstable();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (start, end) in edits {
        if start < at {
            continue;
        }
        out.push_str(&text[at..start]);
        out.push_str(new);
        at = end;
    }
    out.push_str(&text[at..]);
    Some(out)
}

/// The bindings of the panels in `ui` that name an instance at one of
/// `prefixes` (`/out`, `/drums/kick/dc`), or a port or anything inside it:
/// `(file name, line, address)`, in file and source order (a patch's
/// `in-use`, M2.9-3).
pub fn references(ui: &Path, prefixes: &[String]) -> Vec<(String, usize, String)> {
    let mut found = Vec::new();
    for path in panel_files(ui).unwrap_or_default() {
        let Ok(text) = signal_project::read_regular_to_string(&path) else {
            continue;
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for element in elements(&text) {
            for (address, offset) in element.bound() {
                let hit = prefixes.iter().any(|p| {
                    address == p
                        || address
                            .strip_prefix(p.as_str())
                            .is_some_and(|rest| rest.starts_with(['.', '/']))
                });
                if hit {
                    let line = text[..offset.min(text.len())].matches('\n').count() + 1;
                    found.push((name.clone(), line, address.to_owned()));
                }
            }
        }
    }
    found
}

/// The addresses under `prefixes` that the panels in `ui` name in any
/// binding attribute ([`Element::bound`](crate::bindings::Element::bound)), in file order.
pub fn bound_addresses(ui: &Path, prefixes: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for path in panel_files(ui).unwrap_or_default() {
        let Ok(text) = signal_project::read_regular_to_string(&path) else {
            continue;
        };
        for element in elements(&text) {
            for (address, _) in element.bound() {
                let hit = prefixes.iter().any(|p| {
                    address
                        .strip_prefix(p.as_str())
                        .is_some_and(|rest| rest.starts_with('.'))
                });
                if hit {
                    found.push(address.to_owned());
                }
            }
        }
    }
    found
}
