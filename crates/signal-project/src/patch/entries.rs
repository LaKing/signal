//! Entries of the file added, changed and cut, each leaving every other byte.

use std::ops::Range;

use toml_edit::{DocumentMut, Item as TomlItem};

use super::ops::{Edit, Item};
use super::replay::apply_edit;

use super::text::{
    Conn, EntriesTable, Map, Scheme, anchor, line_end, line_start, map, positions_scheme, together,
};
use crate::schematic::{read_positions, set_position};
use crate::write::{inline, number, standard};

// Forward rules: these alone choose formatting, and define what an edit may
// change (the forward-pair rule).

pub(super) type Edits = Vec<Edit>;

fn insert_at(
    t: &mut String,
    scheme: &Scheme<'_>,
    p: usize,
    text: &str,
    inv: &mut Edits,
) -> Result<(), String> {
    let at = anchor(t, &map(t, scheme)?, p)?;
    inv.push(apply_edit(
        t,
        scheme,
        &Edit::Insert {
            at,
            text: text.to_owned(),
        },
        false,
    )?);
    Ok(())
}

fn leading_block(t: &str, own: usize) -> usize {
    let mut block = own;
    while block > 0 {
        let prev = line_start(t, block - 1);
        if t[prev..block].trim_start().starts_with('#') {
            block = prev;
        } else {
            break;
        }
    }
    block
}

fn owns_line(t: &str, r: &Range<usize>) -> bool {
    let rest = t[r.end..line_end(t, r.end)].trim();
    let rest = rest.strip_prefix(',').unwrap_or(rest).trim();
    t[line_start(t, r.start)..r.start].trim().is_empty()
        && (rest.is_empty() || rest.starts_with('#'))
}

/// The bytes a removal takes around an entry on its own lines: its leading
/// comment block (a section also one blank line above it) and the rest of
/// its last line, its trailing comment included.
fn line_cut(t: &str, r: &Range<usize>, section: bool) -> (String, String) {
    let mut block = leading_block(t, line_start(t, r.start));
    if section && block > 0 {
        let prev = line_start(t, block - 1);
        if t[prev..block].trim().is_empty() {
            block = prev;
        }
    }
    (
        t[block..r.start].to_owned(),
        t[r.end..line_end(t, r.end)].to_owned(),
    )
}

/// The separator a removal takes around an entry sharing its line: to the
/// next entry, else from the previous one, else up to the closing bracket.
/// A comment in the separator stays (a neighbour's line keeps its comment):
/// then only the comma after the entry and the spaces after that are taken,
/// or, before the closing bracket, only what follows the comment's line.
fn separator_cut(t: &str, ranges: &[Range<usize>], k: usize, close: usize) -> (String, String) {
    let r = &ranges[k];
    if let Some(next) = ranges.get(k + 1) {
        let between = &t[r.end..next.start];
        let comma = between.find(',');
        match (between.find('#'), comma) {
            (Some(hash), Some(comma)) if comma < hash => {
                let rest = &between[comma + 1..];
                let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                (String::new(), between[..comma + 1 + spaces].to_owned())
            }
            _ => (String::new(), between.to_owned()),
        }
    } else if k > 0 {
        let between = &t[ranges[k - 1].end..r.start];
        match between.rfind('\n') {
            Some(newline) if between.contains('#') => {
                (between[newline + 1..].to_owned(), String::new())
            }
            _ => (between.to_owned(), String::new()),
        }
    } else {
        let tail = &t[r.end..close.max(r.end)];
        (String::new(), tail.trim_end_matches([' ', '\t']).to_owned())
    }
}

fn cut_instance(
    t: &mut String,
    scheme: &Scheme<'_>,
    name: &str,
    inv: &mut Edits,
) -> Result<(), String> {
    let mut found = false;
    // Every piece of it (dotted keys among other entries), the last first.
    loop {
        let m = map(t, scheme)?;
        let Some(k) = m
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name == name)
            .max_by_key(|(_, e)| e.piece)
            .map(|(k, _)| k)
        else {
            break;
        };
        found = true;
        let entry = &m.entries[k];
        if entry.section && !together(t, &entry.range)? {
            return Err(format!(
                "the sections of `{name}` stand apart in the file: put them together, then remove it"
            ));
        }
        let (before, after) = match &m.table {
            Some(EntriesTable::Inline(span)) => {
                let ranges: Vec<Range<usize>> = m.entries.iter().map(|e| e.range.clone()).collect();
                separator_cut(t, &ranges, k, span.end - 1)
            }
            // A table's keys always start their own lines.
            _ => line_cut(t, &entry.range, entry.section),
        };
        let cut = Edit::Cut {
            item: Item::Instance(name.to_owned(), entry.piece),
            before,
            after,
            entry: None,
        };
        inv.push(apply_edit(t, scheme, &cut, false)?);
    }
    if found {
        Ok(())
    } else {
        Err(format!("no instance `{name}`"))
    }
}

/// The bytes a removal of connection `k` takes around it.
fn connection_cut(t: &str, m: &Map, k: usize) -> Result<(String, String), String> {
    let r = m.conns.get(k).ok_or("no such connection")?.range.clone();
    Ok(if m.aot || owns_line(t, &r) {
        line_cut(t, &r, m.aot)
    } else {
        let ranges: Vec<Range<usize>> = m.conns.iter().map(|c| c.range.clone()).collect();
        separator_cut(t, &ranges, k, m.array.map_or(r.end, |(_, close)| close))
    })
}

pub(super) fn cut_connection(t: &mut String, k: usize, inv: &mut Edits) -> Result<(), String> {
    let m = map(t, &Scheme::LEVEL)?;
    let (before, after) = connection_cut(t, &m, k)?;
    let cut = Edit::Cut {
        item: Item::Connection(k),
        before,
        after,
        entry: None,
    };
    inv.push(apply_edit(t, &Scheme::LEVEL, &cut, false)?);
    Ok(())
}

/// connection.add of `entry` (an inline table, or a `[[wiring.connections]]`
/// section in that form), the last element of `connections`.
pub(super) fn add_connection(t: &mut String, entry: &str, inv: &mut Edits) -> Result<(), String> {
    let s = &Scheme::LEVEL;
    let m = map(t, s)?;
    if m.aot {
        let last = m.conns.last().ok_or("no connection section")?.range.clone();
        return insert_at(t, s, line_end(t, last.end), &format!("\n{entry}\n"), inv);
    }
    if let Some((open, _)) = m.array {
        return match m.conns.last().map(|c| c.range.clone()) {
            None if t[open..line_end(t, open)].trim().is_empty() => {
                insert_at(t, s, line_end(t, open), &format!("  {entry},\n"), inv)
            }
            None => insert_at(t, s, open, &format!("\n  {entry},\n"), inv),
            Some(last) if owns_line(t, &last) => {
                let indent = t[line_start(t, last.start)..last.start].to_owned();
                let comma = t[last.end..]
                    .trim_start_matches([' ', '\t'])
                    .starts_with(',');
                if !comma {
                    insert_at(t, s, last.end, ",", inv)?;
                }
                let text = if comma {
                    format!("{indent}{entry},\n")
                } else {
                    format!("{indent}{entry}\n")
                };
                insert_at(t, s, line_end(t, last.end), &text, inv)
            }
            Some(last) => {
                let spaces =
                    t[last.end..].len() - t[last.end..].trim_start_matches([' ', '\t']).len();
                let p = last.end + spaces;
                if t[p..].starts_with(',') {
                    insert_at(t, s, p + 1, &format!("\n  {entry},\n"), inv)
                } else {
                    insert_at(t, s, last.end, &format!(",\n  {entry},\n"), inv)
                }
            }
        };
    }
    if let Some(header) = m.wiring_header {
        return insert_at(
            t,
            s,
            line_end(t, header),
            &format!("connections = [\n  {entry},\n]\n"),
            inv,
        );
    }
    let end = m
        .entries
        .iter()
        .map(|e| e.range.end)
        .max()
        .unwrap_or(m.settings_end);
    insert_at(
        t,
        s,
        line_end(t, end),
        &format!("\n[wiring]\nconnections = [\n  {entry},\n]\n"),
        inv,
    )
}

/// instance.add of `entry` (`name = { … }`), the last key of `[instances]`.
pub(super) fn add_instance(
    t: &mut String,
    scheme: &Scheme<'_>,
    entry: &str,
    inv: &mut Edits,
) -> Result<(), String> {
    let m = map(t, scheme)?;
    let body_last = m
        .entries
        .iter()
        .filter(|e| !e.section)
        .map(|e| e.range.end)
        .max();
    let header = if scheme.connections {
        "instances".to_owned()
    } else {
        scheme.entries[..scheme.depth].join(".")
    };
    match (&m.table, body_last) {
        (Some(EntriesTable::Inline(span)), Some(end)) => {
            let _ = span;
            insert_at(t, scheme, end, &format!(", {entry}"), inv)
        }
        (Some(EntriesTable::Inline(span)), None) => {
            let open = span.start + 1;
            insert_at(t, scheme, open, &format!(" {entry} "), inv)
        }
        (Some(_), Some(end)) => insert_at(t, scheme, line_end(t, end), &format!("{entry}\n"), inv),
        (Some(EntriesTable::Explicit(header_end)), None) => {
            let header_end = *header_end;
            insert_at(
                t,
                scheme,
                line_end(t, header_end),
                &format!("{entry}\n"),
                inv,
            )
        }
        (Some(EntriesTable::Implicit), None) => {
            let end = m
                .entries
                .iter()
                .map(|e| e.range.end)
                .max()
                .unwrap_or(t.len());
            insert_at(
                t,
                scheme,
                line_end(t, end),
                &format!("\n[{header}]\n{entry}\n"),
                inv,
            )
        }
        (None, _) => {
            let end = line_end(t, m.settings_end);
            insert_at(t, scheme, end, &format!("\n[{header}]\n{entry}\n"), inv)
        }
    }
}

fn references(conn: &Conn, name: &str) -> bool {
    [&conn.from, &conn.to]
        .iter()
        .any(|e| e.split('.').next() == Some(name))
}

/// instance.remove: its connections at the level (last first), then it.
pub(super) fn remove_instance(t: &mut String, name: &str, inv: &mut Edits) -> Result<(), String> {
    let m = map(t, &Scheme::LEVEL)?;
    let refs: Vec<usize> = m
        .conns
        .iter()
        .enumerate()
        .filter(|(_, c)| references(c, name))
        .map(|(k, _)| k)
        .collect();
    for k in refs.into_iter().rev() {
        cut_connection(t, k, inv)?;
    }
    cut_instance(t, &Scheme::LEVEL, name, inv)
}

/// Connection `k`'s text with `scale` set (`None`: removed).
fn scaled(entry: &str, aot: bool, scale: Option<f64>) -> Result<String, String> {
    let value = scale.map(number);
    if aot {
        let mut doc: DocumentMut = format!("{entry}\n")
            .parse()
            .map_err(|e: toml_edit::TomlError| e.message().to_owned())?;
        let table = doc
            .get_mut("wiring")
            .and_then(|w| w.get_mut("connections"))
            .and_then(TomlItem::as_array_of_tables_mut)
            .and_then(|a| a.get_mut(0))
            .ok_or("not a connection section")?;
        standard(table, "scale", value);
        let text = doc.to_string();
        return Ok(text.strip_suffix('\n').unwrap_or(&text).to_owned());
    }
    let mut doc: DocumentMut = format!("x = {entry}\n")
        .parse()
        .map_err(|e: toml_edit::TomlError| e.message().to_owned())?;
    let table = doc
        .get_mut("x")
        .and_then(TomlItem::as_inline_table_mut)
        .ok_or("not an inline table")?;
    inline(table, "scale", value, &["from", "to", "scale"]);
    let text = doc.to_string();
    let text = text.strip_prefix("x = ").ok_or("unexpected rendering")?;
    Ok(text.strip_suffix('\n').unwrap_or(text).to_owned())
}

/// connection.scale: the connection is cut as a removal cuts it and put
/// back in place with its new text (each step leaves a file that parses).
pub(super) fn scale_connection(
    t: &mut String,
    k: usize,
    scale: Option<f64>,
    inv: &mut Edits,
) -> Result<(), String> {
    let m = map(t, &Scheme::LEVEL)?;
    let r = m.conns.get(k).ok_or("no such connection")?.range.clone();
    let new = scaled(&t[r.clone()], m.aot, scale)?;
    let (before, after) = connection_cut(t, &m, k)?;
    let start = r.start - before.len();
    let text = format!("{before}{new}{after}");
    let cut = Edit::Cut {
        item: Item::Connection(k),
        before,
        after,
        entry: None,
    };
    inv.push(apply_edit(t, &Scheme::LEVEL, &cut, false)?);
    insert_at(t, &Scheme::LEVEL, start, &text, inv)
}

/// `name`'s position written as `schematic.move` writes it, a stale entry of
/// that name first removed.
pub(super) fn add_position(
    t: &mut String,
    level: &str,
    name: &str,
    x: i64,
    y: i64,
    inv: &mut Edits,
) -> Result<(), String> {
    let scheme = positions_scheme(level);
    if map(t, &scheme)?.entries.iter().any(|e| e.name == name) {
        cut_instance(t, &scheme, name, inv)?;
    }
    let after = set_position(t, level, name, x, y)?;
    let prefix = t
        .bytes()
        .zip(after.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let rest = t.len() - prefix;
    let suffix = t[prefix..]
        .bytes()
        .rev()
        .zip(after[prefix..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count()
        .min(rest);
    if rest != suffix {
        return Err("ui/schematic.toml: the position is not a plain insertion".into());
    }
    if !t.is_char_boundary(prefix) || !after.is_char_boundary(after.len() - rest) {
        return Err("ui/schematic.toml: the position is not a plain insertion".into());
    }
    let inserted = after[prefix..after.len() - rest].to_owned();
    insert_at(t, &scheme, prefix, &inserted, inv)
}

pub(super) fn remove_position(
    t: &mut String,
    level: &str,
    name: &str,
    inv: &mut Edits,
) -> Result<(), String> {
    let scheme = positions_scheme(level);
    if map(t, &scheme)?.entries.iter().any(|e| e.name == name) {
        cut_instance(t, &scheme, name, inv)?;
    }
    Ok(())
}

// The forward-pair rule (untrusted edits).

pub(super) fn forward(
    t: &str,
    f: impl FnOnce(&mut String, &mut Edits) -> Result<(), String>,
) -> Option<String> {
    let mut t = t.to_owned();
    f(&mut t, &mut Vec::new()).ok().map(|()| t)
}

/// `with` holds instance `name` and `without` does not: is one exactly the
/// other's forward instance.remove / instance.add (its entry verbatim)?
pub(super) fn instance_pair(with: &str, without: &str, name: &str) -> bool {
    let (Ok(m), Ok(n)) = (map(with, &Scheme::LEVEL), map(without, &Scheme::LEVEL)) else {
        return false;
    };
    let Some(entry) = m.entries.iter().find(|e| e.name == name) else {
        return false;
    };
    if n.entries.iter().any(|e| e.name == name) {
        return false;
    }
    let text = with[entry.range.clone()].to_owned();
    let whole = m.entries.iter().filter(|e| e.name == name).count() == 1;
    forward(with, |t, inv| remove_instance(t, name, inv)).as_deref() == Some(without)
        || (whole
            && !entry.section
            && forward(without, |t, inv| {
                add_instance(t, &Scheme::LEVEL, &text, inv)
            })
            .as_deref()
                == Some(with))
}

/// `with` holds connection `k` and `without` does not.
pub(super) fn connection_pair(with: &str, without: &str, k: usize) -> bool {
    let (Ok(m), Ok(n)) = (map(with, &Scheme::LEVEL), map(without, &Scheme::LEVEL)) else {
        return false;
    };
    let Some(conn) = m.conns.get(k) else {
        return false;
    };
    if m.conns.len() != n.conns.len() + 1 {
        return false;
    }
    let text = with[conn.range.clone()].to_owned();
    forward(with, |t, inv| cut_connection(t, k, inv)).as_deref() == Some(without)
        || (k + 1 == m.conns.len()
            && forward(without, |t, inv| add_connection(t, &text, inv)).as_deref() == Some(with))
}

pub(super) fn positions_pair(with: &str, without: &str, level: &str, name: &str) -> bool {
    let Some((x, y)) = read_positions(with)
        .ok()
        .and_then(|p| p.get(level).and_then(|l| l.get(name)).copied())
    else {
        return false;
    };
    forward(with, |t, inv| remove_position(t, level, name, inv)).as_deref() == Some(without)
        || forward(without, |t, inv| add_position(t, level, name, x, y, inv)).as_deref()
            == Some(with)
}

/// The connection an untrusted op's edits cut (in the text before them).
pub(super) fn cut_connection_of(edits: &[Edit]) -> Option<usize> {
    edits.iter().find_map(|e| match e {
        Edit::Cut {
            item: Item::Connection(k),
            ..
        } => Some(*k),
        _ => None,
    })
}
