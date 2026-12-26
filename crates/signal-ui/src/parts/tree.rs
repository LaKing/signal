//! A panel's HTML as a tree of the elements a part may hold, and back.

use crate::panel_write::{CONTAINERS, class_token, decode, whitelist};

// The panel tree (`ui/lib/panel-tree.js`).

/// A container's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `div.signal-cards`, a grid of cards.
    Cards,
    /// `section.signal-card`.
    Card,
    /// `div.row`.
    Row,
    /// `div.signal-group`.
    Group,
}

impl Kind {
    pub(super) fn key(self) -> &'static str {
        match self {
            Kind::Cards => "div.signal-cards",
            Kind::Card => "section.signal-card",
            Kind::Row => "div.row",
            Kind::Group => "div.signal-group",
        }
    }

    pub(super) fn element(self) -> (&'static str, &'static str) {
        match self {
            Kind::Cards => ("div", "signal-cards"),
            Kind::Card => ("section", "signal-card"),
            Kind::Row => ("div", "row"),
            Kind::Group => ("div", "signal-group"),
        }
    }

    fn of_key(key: &str) -> Option<Kind> {
        [Kind::Cards, Kind::Card, Kind::Row, Kind::Group]
            .into_iter()
            .find(|k| k.key() == key)
    }
}

/// A node of a panel's content.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// A container, its classes after the required one.
    Container {
        /// Which.
        kind: Kind,
        /// Its classes but the required one.
        classes: Vec<String>,
        /// A card's place on the plate (ADR 0047 §2), as written.
        place: Option<String>,
        /// What it holds.
        children: Vec<Node>,
    },
    /// A heading or description: `h1`, `h2`, `p`.
    Text {
        /// `h1`, `h2` or `p`.
        tag: String,
        /// Its classes.
        classes: Vec<String>,
        /// Its text, its runs of space one space.
        text: String,
    },
    /// A control, its attributes as written (`None`: bare).
    Control {
        /// `signal-knob`, …
        tag: String,
        /// Its attributes in order.
        attributes: Vec<(String, Option<String>)>,
    },
}

impl Node {
    /// A control's attribute.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        match self {
            Node::Control { attributes, .. } => attributes
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.as_deref().unwrap_or("")),
            _ => None,
        }
    }
}

/// `{line}, column {column}` of `offset` in `text`.
pub(super) fn at(text: &str, offset: usize) -> String {
    let before = text.get(..offset).unwrap_or("");
    let line = before.matches('\n').count() + 1;
    let column = before.len() - before.rfind('\n').map_or(0, |i| i + 1) + 1;
    format!("line {line}, column {column}")
}

/// A tag's name at the start of `s`: letters, digits and `-`, lower-cased.
fn tag_name(s: &str) -> Option<String> {
    let len = s
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count();
    (len > 0 && s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic))
        .then(|| s.get(..len).unwrap_or("").to_ascii_lowercase())
}

/// An open element while reading.
pub(super) struct Open {
    pub(super) key: String,
    pub(super) tag: String,
    pub(super) node: Node,
}

/// The content of a `<signal-panel>` as a tree, read as the panel editor
/// reads an existing file (`parseContent`'s read mode: comments skipped,
/// everything else within the whitelist), or why not.
pub fn parse(html: &str) -> Result<Vec<Node>, String> {
    let list = whitelist();
    let mut roots: Vec<Node> = Vec::new();
    let mut stack: Vec<Open> = Vec::new();
    let fail = |offset: usize, message: String| format!("{}: {message}", at(html, offset));
    let mut i = 0;
    while i < html.len() {
        let rest = html.get(i..).unwrap_or("");
        let lt = rest.find('<').map_or(html.len(), |p| i + p);
        if lt > i {
            let chunk = html.get(i..lt).unwrap_or("");
            let text = decode(chunk).map_err(|m| fail(i, m))?;
            match stack.last_mut() {
                Some(Open {
                    node: Node::Text { text: t, .. },
                    ..
                }) => t.push_str(&text),
                _ if !text.trim().is_empty() => {
                    return Err(fail(
                        i,
                        format!(
                            "text \"{}\" is outside a heading or description",
                            text.trim()
                        ),
                    ));
                }
                _ => {}
            }
        }
        if lt >= html.len() {
            break;
        }
        i = lt;
        let rest = html.get(i..).unwrap_or("");
        if rest.starts_with("<!--") {
            let end = rest
                .get(4..)
                .and_then(|r| r.find("-->"))
                .ok_or_else(|| fail(i, "an unterminated comment".to_owned()))?;
            i += 4 + end + 3;
            continue;
        }
        if let Some(after) = rest.strip_prefix("</") {
            let Some(name) = tag_name(after) else {
                return Err(fail(i, "a malformed end tag".to_owned()));
            };
            let close = after.get(name.len()..).unwrap_or("").trim_start();
            if !close.starts_with('>') {
                return Err(fail(i, format!("</{name}> is not closed")));
            }
            match stack.pop() {
                Some(open) if open.tag == name => {
                    let node = open.node;
                    match stack.last_mut() {
                        Some(Open {
                            node: Node::Container { children, .. },
                            ..
                        }) => children.push(node),
                        Some(_) => {
                            return Err(fail(i, format!("</{name}> closes inside a leaf")));
                        }
                        None => roots.push(node),
                    }
                }
                _ => {
                    return Err(fail(
                        i,
                        format!("</{name}> does not close the open element"),
                    ));
                }
            }
            i = html.len() - close.len() + 1;
            continue;
        }
        let Some(tag) = tag_name(rest.get(1..).unwrap_or("")) else {
            return Err(fail(
                i,
                format!(
                    "\"{}\" is not a tag the editor writes",
                    rest.chars().take(2).collect::<String>()
                ),
            ));
        };
        let begin = i;
        i += 1 + tag.len();
        let mut attributes: Vec<(String, Option<String>, usize)> = Vec::new();
        loop {
            let here = html.get(i..).unwrap_or("");
            let spaced = here.len() - here.trim_start().len();
            i += spaced;
            match html.as_bytes().get(i) {
                None => return Err(fail(begin, format!("<{tag}> is not closed"))),
                Some(b'>') => {
                    i += 1;
                    break;
                }
                _ => {}
            }
            if spaced == 0 {
                return Err(fail(
                    i,
                    format!("<{tag}>: attributes are separated by spaces"),
                ));
            }
            let here = html.get(i..).unwrap_or("");
            let len = here
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | '>' | '/' | '=' | '<')
                })
                .unwrap_or(here.len());
            if len == 0 {
                return Err(fail(
                    i,
                    format!("<{tag}>: a stray character where an attribute belongs"),
                ));
            }
            let name = here.get(..len).unwrap_or("").to_ascii_lowercase();
            let offset = i;
            i += len;
            let eq = html.get(i..).unwrap_or("").trim_start();
            let value = if let Some(after) = eq.strip_prefix('=') {
                let quoted = after.trim_start();
                let Some(inner) = quoted.strip_prefix('"') else {
                    return Err(fail(
                        offset,
                        format!("<{tag} {name}>: the value is not in double quotes"),
                    ));
                };
                let Some(close) = inner.find('"') else {
                    return Err(fail(
                        offset,
                        format!("<{tag} {name}>: the value is not closed"),
                    ));
                };
                let start = html.len() - inner.len();
                i = start + close + 1;
                Some(decode(inner.get(..close).unwrap_or("")).map_err(|m| fail(start, m))?)
            } else {
                None
            };
            attributes.push((name, value, offset));
        }
        let classes: Vec<String> = attributes
            .iter()
            .find(|a| a.0 == "class")
            .and_then(|a| a.1.as_deref())
            .unwrap_or("")
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let key = if list.controls.contains_key(&tag) {
            Some("control".to_owned())
        } else if matches!(tag.as_str(), "h1" | "h2" | "p") {
            Some(tag.clone())
        } else {
            let keys: Vec<&str> = CONTAINERS
                .iter()
                .filter(|(_, element, class)| *element == tag && classes.iter().any(|c| c == class))
                .map(|(key, _, _)| *key)
                .collect();
            keys.first()
                .filter(|_| keys.len() == 1)
                .map(|k| (*k).to_owned())
        };
        let Some(key) = key else {
            return Err(fail(
                begin,
                format!("<{tag}> is not an element the editor writes"),
            ));
        };
        let parent = stack.last().map_or("panel", |o| o.key.as_str());
        if !list.fits(parent, &key, &tag) {
            return Err(fail(begin, format!("<{tag}> is not allowed in {parent}")));
        }
        let empty = Vec::new();
        let permitted = match key.as_str() {
            "control" => list.controls.get(&tag).unwrap_or(&empty),
            _ => list.containers.get(&key).map_or(&empty, |(a, _)| a),
        };
        for (n, (name, value, offset)) in attributes.iter().enumerate() {
            if attributes.iter().take(n).any(|a| a.0 == *name) {
                return Err(fail(*offset, format!("<{tag}>: {name} is given twice")));
            }
            if !permitted.contains(name) {
                return Err(fail(
                    *offset,
                    format!("<{tag} {name}>: not an attribute it takes"),
                ));
            }
            if value.is_none() && !list.boolean.contains(name) {
                return Err(fail(*offset, format!("<{tag} {name}>: needs a value")));
            }
        }
        for (n, class) in classes.iter().enumerate() {
            if !class_token(class) || classes.iter().take(n).any(|c| c == class) {
                return Err(fail(
                    begin,
                    format!("<{tag}>: the class \"{class}\" is not a lowercase name given once"),
                ));
            }
        }
        let node = if key == "control" {
            let mut values: Vec<(String, Option<String>)> = Vec::new();
            for (name, value, _) in attributes {
                if name == "class" {
                    if !classes.is_empty() {
                        values.push((name, Some(classes.join(" "))));
                    }
                    continue;
                }
                let bare = list.boolean.contains(&name);
                values.push((
                    name,
                    if bare {
                        None
                    } else {
                        Some(value.unwrap_or_default())
                    },
                ));
            }
            Node::Control {
                tag: tag.clone(),
                attributes: values,
            }
        } else if matches!(key.as_str(), "h1" | "h2" | "p") {
            Node::Text {
                tag: key.clone(),
                classes,
                text: String::new(),
            }
        } else {
            let kind = Kind::of_key(&key).ok_or_else(|| fail(begin, format!("<{tag}>")))?;
            let required = kind.element().1;
            let place = attributes
                .iter()
                .find(|(name, _, _)| name == "place")
                .and_then(|(_, value, _)| value.clone());
            Node::Container {
                kind,
                classes: classes.into_iter().filter(|c| c != required).collect(),
                place,
                children: Vec::new(),
            }
        };
        stack.push(Open { key, tag, node });
    }
    if let Some(open) = stack.last() {
        return Err(format!("<{}> is not closed", open.tag));
    }
    fn trim(node: &mut Node) {
        match node {
            Node::Text { text, .. } => {
                *text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            }
            Node::Container { children, .. } => children.iter_mut().for_each(trim),
            Node::Control { .. } => {}
        }
    }
    roots.iter_mut().for_each(trim);
    Ok(roots)
}

fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn escape_value(s: &str) -> String {
    s.replace('&', "&amp;").replace('"', "&quot;")
}

/// A class attribute as the editor writes it: the required name, then
/// `wide`, `scope`, then the rest.
fn class_text(required: Option<&str>, classes: &[String]) -> String {
    let mut ordered: Vec<&str> = required.into_iter().collect();
    for first in ["wide", "scope"] {
        if classes.iter().any(|c| c == first) {
            ordered.push(first);
        }
    }
    ordered.extend(
        classes
            .iter()
            .map(String::as_str)
            .filter(|c| *c != "wide" && *c != "scope"),
    );
    if ordered.is_empty() {
        String::new()
    } else {
        format!(" class=\"{}\"", escape_value(&ordered.join(" ")))
    }
}

/// The canonical text of a panel's content (`serialize` of
/// `ui/lib/panel-tree.js`): a line per element, two spaces per level from
/// one, attributes in the whitelist's order.
pub fn serialize(nodes: &[Node]) -> String {
    let list = whitelist();
    let rank = |name: &str| {
        list.order
            .iter()
            .position(|o| o == name)
            .unwrap_or(list.order.len())
    };
    fn write(
        node: &Node,
        depth: usize,
        lines: &mut Vec<String>,
        rank: &dyn Fn(&str) -> usize,
        boolean: &[String],
    ) {
        let pad = "  ".repeat(depth);
        match node {
            Node::Control { tag, attributes } => {
                let mut names: Vec<&(String, Option<String>)> = attributes.iter().collect();
                names.sort_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then(a.0.cmp(&b.0)));
                let text: String = names
                    .iter()
                    .map(|(n, v)| {
                        if boolean.contains(n) {
                            format!(" {n}")
                        } else {
                            format!(" {n}=\"{}\"", escape_value(v.as_deref().unwrap_or("")))
                        }
                    })
                    .collect();
                lines.push(format!("{pad}<{tag}{text}></{tag}>"));
            }
            Node::Text { tag, classes, text } => {
                lines.push(format!(
                    "{pad}<{tag}{}>{}</{tag}>",
                    class_text(None, classes),
                    escape_text(text)
                ));
            }
            Node::Container {
                kind,
                classes,
                place,
                children,
            } => {
                let (tag, name) = kind.element();
                let place = place
                    .as_deref()
                    .map(|p| format!(" place=\"{}\"", escape_value(p)))
                    .unwrap_or_default();
                let open = format!("{pad}<{tag}{}{place}>", class_text(Some(name), classes));
                if children.is_empty() {
                    lines.push(format!("{open}</{tag}>"));
                    return;
                }
                lines.push(open);
                for child in children {
                    write(child, depth + 1, lines, rank, boolean);
                }
                lines.push(format!("{pad}</{tag}>"));
            }
        }
    }
    let mut lines = Vec::new();
    for node in nodes {
        write(node, 1, &mut lines, &rank, &list.boolean);
    }
    let mut out = String::from("\n");
    for line in lines {
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// The controls of `nodes` in document order.
pub fn controls(nodes: &[Node]) -> Vec<&Node> {
    fn walk<'n>(node: &'n Node, found: &mut Vec<&'n Node>) {
        match node {
            Node::Control { .. } => found.push(node),
            Node::Container { children, .. } => children.iter().for_each(|c| walk(c, found)),
            Node::Text { .. } => {}
        }
    }
    let mut found = Vec::new();
    nodes.iter().for_each(|n| walk(n, &mut found));
    found
}
