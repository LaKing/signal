//! A project file's text read as its entries, each with its place.

use std::ops::Range;

use toml_edit::{Document, Item as TomlItem, Table, Value};

use super::ops::{Item, Pos};

// The file model: entries and anchors, from toml_edit's spans.

/// Which entries a file holds: a level's instances and connections, or one
/// level's positions in `ui/schematic.toml`.
pub(super) struct Scheme<'a> {
    pub(super) entries: [&'a str; 2],
    pub(super) depth: usize,
    pub(super) connections: bool,
}

impl Scheme<'static> {
    pub(super) const LEVEL: Scheme<'static> = Scheme {
        entries: ["instances", ""],
        depth: 1,
        connections: true,
    };
}

pub(super) fn positions_scheme(level: &str) -> Scheme<'_> {
    if level.is_empty() {
        Scheme {
            entries: ["top", ""],
            depth: 1,
            connections: false,
        }
    } else {
        Scheme {
            entries: ["composite", level],
            depth: 2,
            connections: false,
        }
    }
}

pub(super) struct Entry {
    pub(super) name: String,
    /// Which piece of the instance (dotted keys among other entries).
    pub(super) piece: usize,
    pub(super) range: Range<usize>,
    pub(super) section: bool,
}

pub(super) struct Conn {
    pub(super) range: Range<usize>,
    pub(super) from: String,
    pub(super) to: String,
    pub(super) scale: Option<f64>,
}

pub(super) enum EntriesTable {
    Explicit(usize),
    Implicit,
    Inline(Range<usize>),
}

#[derive(Default)]
pub(super) struct Map {
    pub(super) entries: Vec<Entry>,
    pub(super) conns: Vec<Conn>,
    headers: Vec<(String, Range<usize>)>,
    /// After the connections array's `[`, and its `]`.
    pub(super) array: Option<(usize, usize)>,
    pub(super) aot: bool,
    pub(super) wiring_header: Option<usize>,
    pub(super) table: Option<EntriesTable>,
    pub(super) settings_end: usize,
}

pub(super) fn line_start(t: &str, at: usize) -> usize {
    t[..at].rfind('\n').map_or(0, |i| i + 1)
}

pub(super) fn line_end(t: &str, at: usize) -> usize {
    t[at..].find('\n').map_or(t.len(), |i| at + i + 1)
}

fn spans(item: &TomlItem) -> Option<Range<usize>> {
    match item {
        TomlItem::Value(v) => v.span(),
        _ => item.span(),
    }
}

/// The end of a table's lines, its sub-sections' and dotted keys' among them
/// (at least its header's end): a sub-table's own span is only its header, or
/// the first key that made it.
fn body_end(table: &Table, header_end: usize) -> usize {
    let mut end = header_end;
    for (key, _) in table.iter() {
        let Some((_, item)) = table.get_key_value(key) else {
            continue;
        };
        let last = spans(item).map_or(0, |span| span.end);
        end = end.max(match item {
            TomlItem::Table(sub) => body_end(sub, last),
            TomlItem::ArrayOfTables(subs) => subs.iter().fold(last, |end, sub| {
                end.max(body_end(sub, sub.span().map_or(0, |span| span.end)))
            }),
            _ => last,
        });
    }
    end
}

/// The line of every key a dotted table `sub` holds, each from its first key
/// to its value (`osc.set.x = 1` has its own, beside `osc.module`'s).
fn dotted_lines(t: &str, sub: &Table, lines: &mut Vec<Range<usize>>) -> Result<(), String> {
    for (key, _) in sub.iter() {
        let (k, v) = sub.get_key_value(key).ok_or("no key")?;
        if let TomlItem::Table(inner) = v
            && inner.is_dotted()
        {
            dotted_lines(t, inner, lines)?;
            continue;
        }
        let at = k.span().ok_or("no span")?.start;
        let line = line_start(t, at);
        let start = line + (t[line..at].len() - t[line..at].trim_start().len());
        lines.push(start..spans(v).ok_or("no span")?.end);
    }
    lines.sort_by_key(|line| line.start);
    Ok(())
}

/// The start of every section header at or under `table`, with its path.
fn headers(table: &Table, path: &mut Vec<String>, found: &mut Vec<(usize, Vec<String>)>) {
    if !table.is_implicit()
        && !table.is_dotted()
        && let Some(span) = table.span()
        && !path.is_empty()
    {
        found.push((span.start, path.clone()));
    }
    for (key, item) in table.iter() {
        path.push(key.to_owned());
        match item {
            TomlItem::Table(sub) => headers(sub, path, found),
            TomlItem::ArrayOfTables(subs) => {
                for sub in subs.iter() {
                    headers(sub, path, found);
                }
            }
            _ => {}
        }
        path.pop();
    }
}

/// Whether section `range` of the file holds only one table's sections: a
/// file may write `[instances.x.slot]` far from `[instances.x]`, and what
/// stands between them is not `x`'s to cut.
pub(super) fn together(t: &str, range: &Range<usize>) -> Result<bool, String> {
    let doc = Document::parse(t).map_err(|e| format!("does not parse: {}", e.message()))?;
    let mut found = Vec::new();
    headers(doc.as_table(), &mut Vec::new(), &mut found);
    let Some((_, own)) = found.iter().find(|(at, _)| *at == range.start) else {
        return Ok(true);
    };
    Ok(found
        .iter()
        .filter(|(at, _)| range.contains(at))
        .all(|(_, path)| path.starts_with(own)))
}

pub(super) fn map(t: &str, scheme: &Scheme<'_>) -> Result<Map, String> {
    let doc = Document::parse(t).map_err(|e| format!("does not parse: {}", e.message()))?;
    let mut m = Map::default();
    let mut dotted = Vec::new();
    walk(
        t,
        doc.as_table(),
        &mut Vec::new(),
        scheme,
        &mut m,
        &mut dotted,
    )?;
    pieces(&mut m, dotted);
    m.headers.sort_by_key(|(_, r)| r.start);
    m.entries.sort_by_key(|e| e.range.start);
    Ok(m)
}

/// The instances written as dotted keys (`osc.module = …`): each key line
/// is a piece of its own, wherever it is (other entries may lie between
/// them), so a removal and its undo never anchor inside one.
fn pieces(m: &mut Map, dotted: Vec<(String, Vec<Range<usize>>)>) {
    for (name, mut lines) in dotted {
        lines.sort_by_key(|r| r.start);
        for (piece, range) in lines.into_iter().enumerate() {
            m.entries.push(Entry {
                name: name.clone(),
                piece,
                range,
                section: false,
            });
        }
    }
}

pub(super) fn walk(
    t: &str,
    table: &Table,
    path: &mut Vec<String>,
    scheme: &Scheme<'_>,
    m: &mut Map,
    dotted: &mut Vec<(String, Vec<Range<usize>>)>,
) -> Result<(), String> {
    for (key, item) in table.iter() {
        path.push(key.to_owned());
        let here: Vec<&str> = path.iter().map(String::as_str).collect();
        let entries = here.as_slice() == &scheme.entries[..scheme.depth];
        match item {
            TomlItem::Table(sub) => {
                let header = (!sub.is_implicit() && !sub.is_dotted())
                    .then(|| sub.span())
                    .flatten();
                if let Some(header) = &header {
                    m.headers.push((here.join("."), header.clone()));
                }
                if entries {
                    m.table = Some(match &header {
                        Some(h) => EntriesTable::Explicit(h.end),
                        None => EntriesTable::Implicit,
                    });
                    table_entries(t, sub, m, dotted)?;
                } else {
                    if here == ["project"] || (here == ["composite"] && scheme.connections) {
                        m.settings_end = body_end(sub, header.as_ref().map_or(0, |h| h.end));
                    }
                    if scheme.connections && here == ["wiring"] {
                        m.wiring_header = header.as_ref().map(|h| h.end);
                        connections(sub.get("connections"), m)?;
                    }
                    walk(t, sub, path, scheme, m, dotted)?;
                }
            }
            TomlItem::Value(value) => {
                if let Some(inline_table) = value.as_inline_table() {
                    if entries {
                        let span = value.span().ok_or("an entry has no span")?;
                        m.table = Some(EntriesTable::Inline(span));
                        for (name, _) in inline_table.iter() {
                            let (k, v) = inline_table.get_key_value(name).ok_or("no key")?;
                            let range =
                                k.span().ok_or("no span")?.start..v.span().ok_or("no span")?.end;
                            m.entries.push(Entry {
                                name: name.to_owned(),
                                piece: 0,
                                range,
                                section: false,
                            });
                        }
                    } else if scheme.connections
                        && here == ["wiring"]
                        && let Some(v) = inline_table.get("connections")
                    {
                        array_connections(v, m)?;
                    }
                }
            }
            _ => {}
        }
        path.pop();
    }
    Ok(())
}

fn table_entries(
    t: &str,
    table: &Table,
    m: &mut Map,
    dotted: &mut Vec<(String, Vec<Range<usize>>)>,
) -> Result<(), String> {
    for (name, item) in table.iter() {
        let (range, section) = match item {
            // `[instances.osc]`: from its header to its last value.
            TomlItem::Table(sub) if !sub.is_dotted() => {
                let header = sub.span().ok_or("a section has no span")?;
                (header.start..body_end(sub, header.end), true)
            }
            // `osc.module = …` lines, each from its first key to its value;
            // made pieces once every other entry is known.
            TomlItem::Table(sub) => {
                let mut lines = Vec::new();
                dotted_lines(t, sub, &mut lines)?;
                dotted.push((name.to_owned(), lines));
                continue;
            }
            TomlItem::Value(_) => {
                let (k, v) = table.get_key_value(name).ok_or("no key")?;
                (
                    k.span().ok_or("no span")?.start..spans(v).ok_or("no span")?.end,
                    false,
                )
            }
            _ => continue,
        };
        m.entries.push(Entry {
            name: name.to_owned(),
            piece: 0,
            range,
            section,
        });
    }
    Ok(())
}

pub(super) fn connections(item: Option<&TomlItem>, m: &mut Map) -> Result<(), String> {
    match item {
        Some(TomlItem::ArrayOfTables(tables)) => {
            m.aot = true;
            for table in tables.iter() {
                let header = table.span().ok_or("a section has no span")?;
                let field = |key: &str| {
                    table
                        .get(key)
                        .and_then(TomlItem::as_str)
                        .unwrap_or("")
                        .to_owned()
                };
                let scale = table
                    .get("scale")
                    .and_then(TomlItem::as_value)
                    .and_then(value_number);
                m.conns.push(Conn {
                    range: header.start..body_end(table, header.end),
                    from: field("from"),
                    to: field("to"),
                    scale,
                });
            }
            Ok(())
        }
        Some(TomlItem::Value(value)) => array_connections(value, m),
        _ => Ok(()),
    }
}

fn array_connections(value: &Value, m: &mut Map) -> Result<(), String> {
    let Some(array) = value.as_array() else {
        return Ok(());
    };
    let span = array.span().ok_or("the connections array has no span")?;
    m.array = Some((span.start + 1, span.end - 1));
    for element in array.iter() {
        let range = element.span().ok_or("a connection has no span")?;
        let table = element.as_inline_table();
        let field = |key: &str| {
            table
                .and_then(|t| t.get(key))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned()
        };
        let scale = table.and_then(|t| t.get("scale")).and_then(value_number);
        m.conns.push(Conn {
            range,
            from: field("from"),
            to: field("to"),
            scale,
        });
    }
    Ok(())
}

pub(super) fn value_number(value: &Value) -> Option<f64> {
    value
        .as_float()
        .or_else(|| value.as_integer().map(|i| i as f64))
}

pub(super) fn extent(m: &Map, item: &Item) -> Result<Range<usize>, String> {
    match item {
        Item::Instance(name, piece) => m
            .entries
            .iter()
            .find(|e| &e.name == name && e.piece == *piece)
            .map(|e| e.range.clone())
            .ok_or_else(|| format!("no instance `{name}`")),
        Item::Connection(k) => m
            .conns
            .get(*k)
            .map(|c| c.range.clone())
            .ok_or_else(|| format!("no connection {k}")),
        Item::Table(path) => m
            .headers
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, r)| r.clone())
            .ok_or_else(|| format!("no table `{path}`")),
        Item::Array => m
            .array
            .map(|(open, _)| open..open)
            .ok_or_else(|| "no connections array".to_owned()),
        Item::File => Ok(0..0),
    }
}

pub(super) fn entry_ranges(m: &Map) -> impl Iterator<Item = (Item, &Range<usize>)> {
    m.entries
        .iter()
        .map(|e| (Item::Instance(e.name.clone(), e.piece), &e.range))
        .chain(
            m.conns
                .iter()
                .enumerate()
                .map(|(k, c)| (Item::Connection(k), &c.range)),
        )
}

/// The nearest item edge at or before `p`, and `p`'s offset from it.
pub(super) fn anchor(t: &str, m: &Map, p: usize) -> Result<Pos, String> {
    if p > t.len() {
        return Err("a position past the end".into());
    }
    let mut best = (Item::File, 0);
    let mut take = |item: Item, end: usize| {
        if end <= p && end >= best.1 {
            best = (item, end);
        }
    };
    for (path, r) in &m.headers {
        take(Item::Table(path.clone()), r.end);
    }
    if let Some((open, _)) = m.array {
        take(Item::Array, open);
    }
    for (item, r) in entry_ranges(m) {
        if r.start < p && p < r.end {
            return Err("a position inside an entry".into());
        }
        take(item, r.end);
    }
    Ok(Pos {
        item: best.0,
        offset: p - best.1,
    })
}

/// Where `at` is in `t`: inside it and on a character boundary (an
/// untrusted offset is checked, never trusted to index).
pub(super) fn resolve(t: &str, m: &Map, at: &Pos) -> Result<usize, String> {
    extent(m, &at.item)?
        .end
        .checked_add(at.offset)
        .filter(|p| t.is_char_boundary(*p))
        .ok_or_else(|| "a position outside the text or inside a character".to_owned())
}

/// `t`'s bytes `start..start + len`, when that range is inside `t` on
/// character boundaries.
pub(super) fn span_of(t: &str, start: usize, len: usize) -> Option<(Range<usize>, &str)> {
    let end = start.checked_add(len)?;
    t.get(start..end).map(|text| (start..end, text))
}

pub(super) fn touches(m: &Map, r: &Range<usize>, except: Option<&Item>) -> bool {
    entry_ranges(m).any(|(item, e)| Some(&item) != except && e.start < r.end && r.start < e.end)
}
