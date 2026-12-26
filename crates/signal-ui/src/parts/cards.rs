//! The cards of a panel: their titles, ids and slots.

use toml_edit::{DocumentMut, Item, Value};

use super::tree::{Kind, Node, parse};
use crate::bindings::{SLOT_ELEMENT, panel_content};

// Card ids (`ui/app/lib/cards.js`).

/// A heading's slug: lower-case letters and digits, the rest as single
/// `-`, at most 64 characters, else `card`. Latin letters with marks lose
/// them, as the page's NFKD does.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in text.chars() {
        let folded = fold(c);
        for c in folded.chars() {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                if dash && !out.is_empty() {
                    out.push('-');
                }
                dash = false;
                out.push(c);
            } else {
                dash = true;
            }
        }
    }
    let cut: String = out.chars().take(64).collect();
    let cut = cut.trim_matches('-').to_owned();
    if cut.is_empty() {
        "card".to_owned()
    } else {
        cut
    }
}

/// A Latin letter without its marks (the common ones NFKD decomposes).
fn fold(c: char) -> String {
    const TABLE: [(&str, char); 14] = [
        ("àáâãäåāăą", 'a'),
        ("ÀÁÂÃÄÅĀĂĄ", 'A'),
        ("çćĉċč", 'c'),
        ("ÇĆĈĊČ", 'C'),
        ("èéêëēĕėęě", 'e'),
        ("ÈÉÊËĒĔĖĘĚ", 'E'),
        ("ìíîïĩīĭį", 'i'),
        ("ÌÍÎÏĨĪĬĮ", 'I'),
        ("ñńņň", 'n'),
        ("òóôõöōŏő", 'o'),
        ("ÒÓÔÕÖŌŎŐ", 'O'),
        ("ùúûüũūŭůűų", 'u'),
        ("ÙÚÛÜŨŪŬŮŰŲ", 'U'),
        ("ýÿ", 'y'),
    ];
    for (from, to) in TABLE {
        if from.contains(c) {
            return to.to_string();
        }
    }
    c.to_string()
}

/// The ids of cards titled `titles`, in order: each title's slug, made
/// unique with `-2`, `-3`, … (`cardIds` of the page, for cards without an
/// `id`).
pub fn card_ids(titles: &[String]) -> Vec<String> {
    let mut taken: Vec<String> = Vec::new();
    for title in titles {
        let base = slug(title);
        let mut id = base.clone();
        let mut n = 2;
        while taken.contains(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        taken.push(id);
    }
    taken
}

/// A card's title as the page reads it: its first heading's text; an open
/// slot card's, its slot's name.
pub(super) fn card_title(node: &Node) -> Option<String> {
    match node {
        Node::Container {
            kind: Kind::Card,
            children,
            ..
        } => Some(
            children
                .iter()
                .find_map(|c| match c {
                    Node::Text { tag, text, .. } if tag != "p" => Some(text.clone()),
                    _ => None,
                })
                .unwrap_or_default(),
        ),
        Node::Control { tag, .. } if tag == SLOT_ELEMENT => Some(
            node.attribute("bind")
                .unwrap_or("")
                .trim()
                .trim_start_matches('/')
                .to_owned(),
        ),
        _ => None,
    }
}

/// The cards of a panel's content in the page's order.
pub(super) fn cards_of(nodes: &[Node]) -> Vec<&Node> {
    let mut cards = Vec::new();
    for node in nodes {
        if let Node::Container {
            kind: Kind::Cards,
            children,
            ..
        } = node
        {
            cards.extend(children.iter().filter(|c| card_title(c).is_some()));
        }
    }
    cards
}

/// The id of the open slot card of slot `name` (`ui/app/lib/cards.js`):
/// `slot.<name>`, which no heading's slug (no `.`) nor a part's card id
/// (`<slot>:<id>`) can be, so it never shifts another card's id.
pub fn slot_card_id(name: &str) -> String {
    format!("slot.{name}")
}

/// The ids `ui/windows.toml` gives the cards of the panel file `text`, in
/// order ([`host_card_ids`]); none when it does not read.
pub fn window_card_ids(text: &str) -> Vec<String> {
    let nodes = panel_content(text)
        .ok()
        .and_then(|(start, end)| parse(text.get(start..end).unwrap_or("")).ok())
        .unwrap_or_default();
    host_card_ids(&cards_of(&nodes))
}

/// The ids of a host panel's cards, in order (`cardsOf` of the page): an
/// open slot card's `slot.<name>`; every other card its heading's slug,
/// made unique among those.
pub fn host_card_ids(cards: &[&Node]) -> Vec<String> {
    let headed: Vec<String> = cards
        .iter()
        .filter(|c| !matches!(c, Node::Control { .. }))
        .filter_map(|c| card_title(c))
        .collect();
    let mut slugs = card_ids(&headed).into_iter();
    cards
        .iter()
        .map(|c| match c {
            Node::Control { .. } => slot_card_id(&card_title(c).unwrap_or_default()),
            _ => slugs.next().unwrap_or_default(),
        })
        .collect()
}

/// The open slot card of slot `name`.
pub fn slot_card(name: &str) -> Node {
    placed_slot_card(name, None)
}

/// The open slot card of slot `name` at `place` on the plate (ADR 0047:
/// the place of the card it replaces), or with none.
pub(super) fn placed_slot_card(name: &str, place: Option<&str>) -> Node {
    let mut attributes = vec![("bind".to_owned(), Some(format!("/{name}")))];
    if let Some(place) = place {
        attributes.push(("place".to_owned(), Some(place.to_owned())));
    }
    Node::Control {
        tag: SLOT_ELEMENT.to_owned(),
        attributes,
    }
}

/// The panel file `text` with its `<signal-panel>` content replaced.
pub fn with_content(text: &str, content: &str) -> Option<String> {
    let (start, end) = panel_content(text).ok()?;
    Some(crate::panel_write::replace(text, (start, end), content))
}

/// `ui/windows.toml`'s `text` with every card id of `renames` in a
/// window's `cards` rewritten (old → new, all at once); a window that now
/// holds a card of slot `slot`'s part (`<slot>:…`) holds its open slot card
/// too, before it, so the header stays with its cards. `None` when nothing
/// changes.
pub fn rename_cards(
    text: &str,
    renames: &[(String, String)],
    slot: Option<&str>,
) -> Option<String> {
    if renames.is_empty() {
        return None;
    }
    let mut doc: DocumentMut = text.parse().ok()?;
    let mut changed = false;
    let layouts = doc.get_mut("layout").and_then(Item::as_table_like_mut)?;
    for (_, entry) in layouts.iter_mut() {
        let Some(windows) = entry
            .as_table_like_mut()
            .and_then(|t| t.get_mut("windows"))
            .and_then(Item::as_array_of_tables_mut)
        else {
            continue;
        };
        for window in windows.iter_mut() {
            let Some(cards) = window.get_mut("cards").and_then(Item::as_array_mut) else {
                continue;
            };
            let mut first_part = None;
            for (i, card) in cards.iter_mut().enumerate() {
                let Some(id) = card.as_str() else {
                    continue;
                };
                if let Some((_, new)) = renames.iter().find(|(old, _)| old == id) {
                    if slot.is_some_and(|s| new.starts_with(&format!("{s}:"))) {
                        first_part.get_or_insert(i);
                    }
                    let decor = card.decor().clone();
                    let mut value = Value::from(new.as_str());
                    *value.decor_mut() = decor;
                    *card = value;
                    changed = true;
                }
            }
            if let (Some(at), Some(slot)) = (first_part, slot) {
                let header = slot_card_id(slot);
                if !cards.iter().any(|c| c.as_str() == Some(header.as_str())) {
                    // In the place of the card it goes before, with its spacing.
                    let prefix = cards
                        .get(at)
                        .and_then(|c| c.decor().prefix().cloned())
                        .unwrap_or_default();
                    let mut value = Value::from(header.as_str());
                    value.decor_mut().set_prefix(prefix);
                    cards.insert_formatted(at, value);
                    if let Some(next) = cards.get_mut(at + 1) {
                        next.decor_mut().set_prefix(" ");
                    }
                }
            }
        }
    }
    changed.then(|| doc.to_string())
}
