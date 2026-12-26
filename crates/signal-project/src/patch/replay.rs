//! An edit applied to the text: where it was, or where its entry moved to.

use std::ops::Range;

use super::ops::{Edit, Item, Pos};

use super::text::{Conn, Scheme, anchor, entry_ranges, extent, map, resolve, span_of, touches};
use super::{PatchError, bad, refused};

/// Applies `edit`; returns its inverse. `checked`: the edit is untrusted
/// (gap rules, `bad-value`).
pub(super) fn apply_edit(
    t: &mut String,
    scheme: &Scheme<'_>,
    edit: &Edit,
    checked: bool,
) -> Result<Edit, String> {
    let m = map(t, scheme)?;
    let inverse = match edit {
        Edit::Insert { at, text } => {
            let p = resolve(t, &m, at)?;
            if entry_ranges(&m).any(|(_, r)| r.start < p && p < r.end) {
                return Err("an insert inside an entry".into());
            }
            t.insert_str(p, text);
            let after = map(t, scheme)?;
            let end = p + text.len();
            let inside: Vec<(Item, Range<usize>)> = entry_ranges(&after)
                .filter(|(_, r)| r.start < end && p < r.end || (r.start >= p && r.end <= end))
                .map(|(i, r)| (i, r.clone()))
                .collect();
            match inside.as_slice() {
                [] => Edit::Delete {
                    at: at.clone(),
                    text: text.clone(),
                },
                [(item, r)] if r.start >= p && r.end <= end => Edit::Cut {
                    item: item.clone(),
                    before: t[p..r.start].to_owned(),
                    after: t[r.end..end].to_owned(),
                    entry: Some(t[r.clone()].to_owned()),
                },
                _ => return Err("an insert holds one entry at most, whole".into()),
            }
        }
        Edit::Delete { at, text } => {
            let p = resolve(t, &m, at)?;
            let r = match span_of(t, p, text.len()) {
                Some((r, there)) if there == text => r,
                _ => return Err("the bytes to delete differ".into()),
            };
            if checked && touches(&m, &r, None) {
                return Err("a delete crosses an entry".into());
            }
            t.replace_range(r, "");
            Edit::Insert {
                at: at.clone(),
                text: text.clone(),
            }
        }
        Edit::Cut {
            item,
            before,
            after,
            ..
        } => {
            if !matches!(item, Item::Instance(..) | Item::Connection(_)) {
                return Err("only an entry is cut".into());
            }
            let r = extent(&m, item)?;
            let b = r
                .start
                .checked_sub(before.len())
                .and_then(|s| span_of(t, s, before.len()));
            let a = span_of(t, r.end, after.len());
            let (b, a) = match (b, a) {
                (Some((b, there_b)), Some((a, there_a)))
                    if there_b == before && there_a == after =>
                {
                    (b, a)
                }
                _ => return Err("the bytes around the cut differ".into()),
            };
            if checked && (touches(&m, &b, Some(item)) || touches(&m, &a, Some(item))) {
                return Err("a cut reaches into another entry".into());
            }
            let removed = t[b.start..a.end].to_owned();
            t.replace_range(b.start..a.end, "");
            let at = anchor(t, &map(t, scheme)?, b.start)?;
            Edit::Insert { at, text: removed }
        }
    };
    map(t, scheme)?;
    Ok(inverse)
}

/// Applies untrusted `edits` in order; returns their inverse.
pub(super) fn run_checked(
    t: &mut String,
    scheme: &Scheme<'_>,
    edits: &[Edit],
) -> Result<Vec<Edit>, PatchError> {
    run_relocated(t, scheme, edits, false)
}

/// [`run_checked`]; `relocated` (a cut [`relocate`] moved): the insert
/// right after that cut goes where the cut took its entry, as the inverse
/// of a cut and put back (`connection.scale`) always does, since its own
/// anchor (the wire before, by index) may have moved or gone.
pub(super) fn run_relocated(
    t: &mut String,
    scheme: &Scheme<'_>,
    edits: &[Edit],
    relocated: bool,
) -> Result<Vec<Edit>, PatchError> {
    let mut inverse: Vec<Edit> = Vec::new();
    let mut put_back: Option<Pos> = None;
    for edit in edits {
        let moved;
        let edit = match (put_back.take(), edit) {
            (Some(at), Edit::Insert { text, .. }) => {
                moved = Edit::Insert {
                    at,
                    text: text.clone(),
                };
                &moved
            }
            _ => edit,
        };
        let cut = matches!(edit, Edit::Cut { entry: Some(_), .. });
        if let Edit::Cut {
            item,
            entry: Some(expected),
            ..
        } = edit
        {
            still(t, scheme, item, expected)?;
        }
        let undo = apply_edit(t, scheme, edit, true).map_err(bad)?;
        if relocated
            && cut
            && let Edit::Insert { at, .. } = &undo
        {
            put_back = Some(at.clone());
        }
        inverse.push(undo);
    }
    inverse.reverse();
    Ok(inverse)
}

/// Connection anchors are indexes, so a wire removed elsewhere before the
/// one an inverse cuts shifts it (second review, item 2). When the
/// connection at the cut's index is not its `entry` but exactly one
/// connection is, the cut names that one instead (and `true`: the insert
/// after it is put where it cuts, [`run_relocated`]); otherwise `edits` as
/// they are, which the precondition then refuses if the wire is gone.
pub(super) fn relocate(t: &str, edits: &[Edit]) -> (Vec<Edit>, bool) {
    let unmoved = || (edits.to_vec(), false);
    let cut = edits.iter().find_map(|e| match e {
        Edit::Cut {
            item: Item::Connection(k),
            entry: Some(entry),
            ..
        } => Some((*k, entry)),
        _ => None,
    });
    let (Some((k, entry)), Ok(m)) = (cut, map(t, &Scheme::LEVEL)) else {
        return unmoved();
    };
    let text = |c: &Conn| &t[c.range.clone()];
    if m.conns.get(k).is_some_and(|c| text(c) == entry.as_str()) {
        return unmoved();
    }
    let found: Vec<usize> = (0..m.conns.len())
        .filter(|&j| text(&m.conns[j]) == entry.as_str())
        .collect();
    let [j] = found[..] else {
        return unmoved();
    };
    let moved = edits
        .iter()
        .map(|e| match e {
            Edit::Cut {
                item: Item::Connection(i),
                before,
                after,
                entry: Some(entry),
            } if *i == k => Edit::Cut {
                item: Item::Connection(j),
                before: before.clone(),
                after: after.clone(),
                entry: Some(entry.clone()),
            },
            other => other.clone(),
        })
        .collect();
    (moved, true)
}

/// A cut's precondition ([`Edit::Cut`]'s `entry`): the entry `item` of `t`
/// still says `expected` (a connection byte for byte; an instance but for
/// its numbers), else `changed`.
fn still(t: &str, scheme: &Scheme<'_>, item: &Item, expected: &str) -> Result<(), PatchError> {
    let m = map(t, scheme).map_err(bad)?;
    // A missing entry is the cut's own refusal (`bad-value`), as before.
    let Ok(r) = extent(&m, item) else {
        return Ok(());
    };
    let now = &t[r];
    let same = match item {
        Item::Instance(..) => now == expected || same_but_numbers(now, expected),
        _ => now == expected,
    };
    if same {
        return Ok(());
    }
    let message = match item {
        Item::Instance(name, _) => format!(
            "not undone: instance `{name}` changed elsewhere since this change was made (it was `{}`); the newer edit is kept",
            expected.trim()
        ),
        _ => format!(
            "not undone: `{}` changed elsewhere since this change was made (it is no longer in the file as the change left it, changed or removed); the newer edit is kept",
            expected.trim()
        ),
    };
    Err(refused("changed", message))
}

/// Whether two instance entries (or pieces of one) say the same but for
/// their numbers (parameters a `commit` writes, positions): their other
/// values, by key path, are equal. Text that does not read as TOML on its
/// own is compared byte for byte.
fn same_but_numbers(a: &str, b: &str) -> bool {
    fn leaves(path: String, value: &toml::Value, out: &mut Vec<(String, String)>) {
        match value {
            toml::Value::Integer(_) | toml::Value::Float(_) => {}
            toml::Value::Table(t) => {
                for (k, v) in t {
                    leaves(format!("{path}.{k}"), v, out);
                }
            }
            toml::Value::Array(items) => {
                for (i, v) in items.iter().enumerate() {
                    leaves(format!("{path}[{i}]"), v, out);
                }
            }
            other => out.push((path, other.to_string())),
        }
    }
    let read = |text: &str| {
        let table = text.parse::<toml::Table>().ok()?;
        let mut out = Vec::new();
        leaves(String::new(), &toml::Value::Table(table), &mut out);
        out.sort();
        Some(out)
    };
    matches!((read(a), read(b)), (Some(x), Some(y)) if x == y)
}
