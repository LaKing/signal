//! Controls moved into a part when their modules are grouped, and back.

use toml_edit::{DocumentMut, Item, Value};

use super::cards::{
    card_ids, card_title, cards_of, host_card_ids, placed_slot_card, slot_card, slot_card_id,
};
use super::tree::{Kind, Node, controls, parse, serialize};
use super::{bind_list, relative_address, root_address};
use crate::bindings::SLOT_ELEMENT;

// Group into slot: the host's controls on the instance moved into its part.

/// What Group into slot does to `ui/main.html` (ADR 0046 §8).
#[derive(Clone, Debug, PartialEq)]
pub struct Grouped {
    /// The main panel's new content.
    pub host: String,
    /// The part's content, when a control moved.
    pub part: Option<String>,
    /// Card ids that changed: a card moved into the part, old →
    /// `<slot>:<id>`; a card left whose id the move changed (a later card
    /// of the same heading), old → new.
    pub cards: Vec<(String, String)>,
    /// How many controls moved.
    pub moved: usize,
}

/// Whether control `node` binds only inside `root` (every address of its
/// `bind`, at least one), and those addresses made relative.
fn movable(node: &Node, relative_of: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let Node::Control { tag, .. } = node else {
        return None;
    };
    if tag == SLOT_ELEMENT {
        return None;
    }
    let bind = node.attribute("bind")?;
    let addresses = bind_list(bind);
    if addresses.is_empty() {
        return None;
    }
    let relative: Option<Vec<String>> = addresses.iter().map(|a| relative_of(a)).collect();
    relative.map(|r| r.join(" "))
}

/// `node` with only the controls `keep` says yes to (by their index in
/// document order, counted from `*next`); empty rows and groups dropped.
pub(super) fn filtered(
    node: &Node,
    keep: &dyn Fn(usize) -> bool,
    next: &mut usize,
) -> Option<Node> {
    match node {
        Node::Control { .. } => {
            let index = *next;
            *next += 1;
            keep(index).then(|| node.clone())
        }
        Node::Text { .. } => Some(node.clone()),
        Node::Container {
            kind,
            classes,
            place,
            children,
        } => {
            let kept: Vec<Node> = children
                .iter()
                .filter_map(|c| filtered(c, keep, next))
                .collect();
            let holds = kept.iter().any(|c| !matches!(c, Node::Text { .. }));
            let gone = matches!(kind, Kind::Row | Kind::Group) && !holds;
            (!gone).then(|| Node::Container {
                kind: *kind,
                classes: classes.clone(),
                place: place.clone(),
                children: kept,
            })
        }
    }
}

/// The number of controls under `node`.
pub(super) fn count(node: &Node) -> usize {
    match node {
        Node::Control { .. } => 1,
        Node::Container { children, .. } => children.iter().map(count).sum(),
        Node::Text { .. } => 0,
    }
}

/// `node` with every control's bind made relative to `root` (the moved
/// ones bind only inside it).
fn rebound(node: Node, relative_of: &dyn Fn(&str) -> Option<String>) -> Node {
    rebound_attributes(node, relative_of, &|n| n == "bind")
}

/// [`rebound`] for every attribute `which` names, each address mapped by
/// `relative_of` where it gives one (kept where it gives none).
fn rebound_attributes(
    node: Node,
    relative_of: &dyn Fn(&str) -> Option<String>,
    which: &dyn Fn(&str) -> bool,
) -> Node {
    match node {
        Node::Control { tag, attributes } => Node::Control {
            attributes: attributes
                .into_iter()
                .map(|(n, v)| {
                    if which(&n) {
                        let relative = v.as_deref().and_then(|b| {
                            if n == "bind" {
                                bind_list(b)
                                    .iter()
                                    .map(|a| relative_of(a))
                                    .collect::<Option<Vec<String>>>()
                            } else {
                                Some(
                                    bind_list(b)
                                        .iter()
                                        .map(|a| relative_of(a).unwrap_or_else(|| (*a).to_owned()))
                                        .collect(),
                                )
                            }
                        });
                        (n, relative.map(|r| r.join(" ")).or(v))
                    } else {
                        (n, v)
                    }
                })
                .collect(),
            tag,
        },
        // ADR 0047: a place is the host plate's; in the part the card has none.
        Node::Container {
            kind,
            classes,
            children,
            ..
        } => Node::Container {
            kind,
            classes,
            place: None,
            children: children
                .into_iter()
                .map(|c| rebound_attributes(c, relative_of, which))
                .collect(),
        },
        text => text,
    }
}

/// Group into slot on the main panel's content `html` (ADR 0046 §8): the
/// controls whose every bind lies in the top-level instance `instance`
/// (those of `select` among them, by their index among the panel's
/// controls, when given) move into the part, binds made relative, labels,
/// skins, rows and groups kept. A card left with nothing but moved
/// controls is replaced in its place by the open slot card, and the part
/// keeps its heading (and so its id); a card that keeps other controls
/// keeps them, and the open slot card is inserted after it. With nothing
/// to move, the open slot card goes at the end of the first grid. `Err`:
/// the content is not one the editor writes.
pub fn group_content(
    html: &str,
    instance: &str,
    select: Option<&[usize]>,
) -> Result<Grouped, String> {
    let root = format!("/{instance}");
    moved_content(html, instance, &|a| relative_address(a, &root), select)
}

/// Make instrument on the main panel's content `html` (ADR 0051 §5): as
/// [`group_content`], for the controls whose every bind lies in one of the
/// top-level `instances` that moved into slot `slot`'s own inside; their
/// binds keep their text, which in the part names the same instance inside
/// the slot (`/kick.level` is `/rhythm/kick.level`).
pub fn make_content(html: &str, slot: &str, made: &[(String, String)]) -> Result<Grouped, String> {
    // `/inst.port` → `/slot.port`, for every port the slot took.
    let absolute = |a: &str| {
        let endpoint = a.strip_prefix('/')?;
        made.iter()
            .find(|(old, _)| old == endpoint)
            .map(|(_, new)| format!("/{new}"))
    };
    let root = format!("/{slot}");
    let relative = |a: &str| relative_address(&absolute(a)?, &root);
    let binds = |n: &str| n == "bind" || n.ends_with("-bind");
    moved_with(
        html,
        slot,
        (&relative, &|node| {
            rebound_attributes(node, &relative, &binds)
        }),
        &|node| rebound_attributes(node, &absolute, &binds),
        None,
    )
}

/// The controls `relative_of` makes relative (every bind of theirs) moved
/// into slot `instance`'s part.
fn moved_content(
    html: &str,
    instance: &str,
    relative_of: &dyn Fn(&str) -> Option<String>,
    select: Option<&[usize]>,
) -> Result<Grouped, String> {
    moved_with(
        html,
        instance,
        (relative_of, &|node| rebound(node, relative_of)),
        &|node| node,
        select,
    )
}

/// Which controls move (their `bind` made relative) and how each is written.
pub(super) type Moving<'a> = (&'a dyn Fn(&str) -> Option<String>, &'a dyn Fn(Node) -> Node);

/// What moves into slot `instance`'s part: the controls whose `bind`
/// `relative_of` makes relative, each written by `moving` (its binds made
/// relative); every control staying in the host written by `staying`.
fn moved_with(
    html: &str,
    instance: &str,
    (relative_of, moving_node): Moving<'_>,
    staying: &dyn Fn(Node) -> Node,
    select: Option<&[usize]>,
) -> Result<Grouped, String> {
    let nodes = parse(html)?;
    let all = controls(&nodes);
    let moving: Vec<bool> = all
        .iter()
        .enumerate()
        .map(|(i, c)| movable(c, relative_of).is_some() && select.is_none_or(|s| s.contains(&i)))
        .collect();
    let moved = moving.iter().filter(|m| **m).count();
    let old_ids = host_card_ids(&cards_of(&nodes));
    let mut host: Vec<Node> = Vec::new();
    let mut part_cards: Vec<Node> = Vec::new();
    // Each host card: its old id, whether it went whole into the part.
    let mut whole: Vec<(String, usize)> = Vec::new();
    let mut placed = false;
    let mut next = 0;
    let mut card_index = 0;
    // The host's cards after the move, each with the card it was (none: the new slot card).
    let mut origins: Vec<Option<usize>> = Vec::new();
    for node in &nodes {
        let Node::Container {
            kind: Kind::Cards,
            classes,
            place: grid_place,
            children,
        } = node
        else {
            next += count(node);
            host.push(staying(node.clone()));
            continue;
        };
        let mut kept: Vec<Node> = Vec::new();
        for child in children {
            let is_card = card_title(child).is_some();
            let index = card_index;
            let id = if is_card {
                card_index += 1;
                old_ids.get(index).cloned().unwrap_or_default()
            } else {
                String::new()
            };
            let origin = is_card.then_some(index);
            let start = next;
            let n = count(child);
            next += n;
            let ours: Vec<usize> = (start..start + n)
                .filter(|i| moving.get(*i).copied().unwrap_or(false))
                .collect();
            if ours.is_empty()
                || !matches!(
                    child,
                    Node::Container {
                        kind: Kind::Card,
                        ..
                    }
                )
            {
                kept.push(staying(child.clone()));
                if is_card {
                    origins.push(origin);
                }
                continue;
            }
            let mut from = start;
            let part = filtered(child, &|i| ours.contains(&i), &mut from);
            if let Some(part) = part {
                part_cards.push(moving_node(part));
            }
            if ours.len() == n {
                // Nothing but moved controls: the part keeps it.
                whole.push((id, part_cards.len() - 1));
                if !placed {
                    // In its place on the plate (ADR 0047).
                    let place = match child {
                        Node::Container { place, .. } => place.as_deref(),
                        _ => None,
                    };
                    kept.push(placed_slot_card(instance, place));
                    origins.push(None);
                    placed = true;
                }
            } else {
                let mut from = start;
                if let Some(rest) = filtered(child, &|i| !ours.contains(&i), &mut from) {
                    kept.push(staying(rest));
                    origins.push(origin);
                }
                if !placed {
                    kept.push(slot_card(instance));
                    origins.push(None);
                    placed = true;
                }
            }
        }
        host.push(Node::Container {
            kind: Kind::Cards,
            classes: classes.clone(),
            place: grid_place.clone(),
            children: kept,
        });
    }
    if !placed {
        match host.iter_mut().find_map(|n| match n {
            Node::Container {
                kind: Kind::Cards,
                children,
                ..
            } => Some(children),
            _ => None,
        }) {
            Some(children) => {
                children.push(slot_card(instance));
                origins.push(None);
            }
            None => host.push(Node::Container {
                kind: Kind::Cards,
                classes: Vec::new(),
                place: None,
                children: vec![slot_card(instance)],
            }),
        }
    }
    let part_titles: Vec<String> = part_cards.iter().filter_map(card_title).collect();
    let part_ids = card_ids(&part_titles);
    let mut cards: Vec<(String, String)> = whole
        .into_iter()
        .filter(|(id, _)| !id.is_empty())
        .filter_map(|(id, at)| {
            part_ids
                .get(at)
                .map(|new| (id, format!("{instance}:{new}")))
        })
        .collect();
    // A card left keeps its window: an id the move shifted is renamed too.
    let new_ids = host_card_ids(&cards_of(&host));
    for (new, origin) in new_ids.iter().zip(&origins) {
        if let Some(old) = origin.and_then(|i| old_ids.get(i))
            && old != new
        {
            cards.push((old.clone(), new.clone()));
        }
    }
    let part = (!part_cards.is_empty()).then(|| {
        serialize(&[Node::Container {
            kind: Kind::Cards,
            classes: Vec::new(),
            place: None,
            children: part_cards,
        }])
    });
    Ok(Grouped {
        host: serialize(&host),
        part,
        cards,
        moved,
    })
}

/// `node` with every control's relative bind rooted at `root` (the
/// inverse of [`rebound`]): what Ungroup writes back into the host panel.
pub(super) fn rooted(node: Node, root: &str) -> Node {
    match node {
        Node::Control { tag, attributes } => Node::Control {
            attributes: attributes
                .into_iter()
                .map(|(n, v)| {
                    if n == "bind" {
                        let absolute = v.as_deref().and_then(|b| {
                            bind_list(b)
                                .iter()
                                .map(|a| root_address(a, root).ok())
                                .collect::<Option<Vec<String>>>()
                        });
                        (n, absolute.map(|r| r.join(" ")).or(v))
                    } else {
                        (n, v)
                    }
                })
                .collect(),
            tag,
        },
        Node::Container {
            kind,
            classes,
            place,
            children,
        } => Node::Container {
            kind,
            classes,
            place,
            children: children.into_iter().map(|c| rooted(c, root)).collect(),
        },
        text => text,
    }
}

/// Ungroup on the main panel's content `html` (ADR 0046 §8, phase 2): the
/// open slot card of top-level slot `slot` replaced in its place by the
/// cards of its part (`part`: the part's `<signal-panel>` content, `None`
/// when it has none), every bind rooted at `/<slot>`, the first card taking
/// the slot card's place on the plate. Without the slot card in the panel,
/// the part's cards go at the end of the first grid. `Err`: a content the
/// editor does not write. With the content, the card ids `ui/windows.toml`
/// renames back: each part card's (`<slot>:<id>`) to its id in the host.
pub type Ungrouped = (String, Vec<(String, String)>);

/// [`ungroup_content`]'s work.
pub fn ungroup_content(html: &str, slot: &str, part: Option<&str>) -> Result<Ungrouped, String> {
    let root = format!("/{slot}");
    let mut cards: Vec<Node> = Vec::new();
    if let Some(part) = part {
        for node in parse(part)? {
            match node {
                Node::Container {
                    kind: Kind::Cards,
                    children,
                    ..
                } => cards.extend(children.into_iter().map(|c| rooted(c, &root))),
                other => cards.push(rooted(other, &root)),
            }
        }
    }
    let is_ours = |node: &Node| {
        matches!(node, Node::Control { tag, .. } if tag == SLOT_ELEMENT)
            && node.attribute("bind").map(str::trim) == Some(root.as_str())
    };
    let part_titles: Vec<String> = cards.iter().filter_map(card_title).collect();
    let part_ids = card_ids(&part_titles);
    let mut host = parse(html)?;
    // Where the inserted cards land among the host's cards.
    let landing = cards_of(&host).iter().position(|c| is_ours(c));
    let mut placed = false;
    for node in &mut host {
        let Node::Container {
            kind: Kind::Cards,
            children,
            ..
        } = node
        else {
            continue;
        };
        let Some(at) = children.iter().position(is_ours) else {
            continue;
        };
        let place = children
            .get(at)
            .and_then(|n| n.attribute("place"))
            .map(str::to_owned);
        let mut instead = cards.clone();
        if let Some(Node::Container { place: first, .. }) = instead.first_mut()
            && place.is_some()
        {
            *first = place;
        }
        children.splice(at..=at, instead);
        placed = true;
        break;
    }
    let landing = if placed {
        landing
    } else {
        Some(cards_of(&host).len())
    };
    if !placed && !cards.is_empty() {
        match host.iter_mut().find_map(|n| match n {
            Node::Container {
                kind: Kind::Cards,
                children,
                ..
            } => Some(children),
            _ => None,
        }) {
            Some(children) => children.extend(cards),
            None => host.push(Node::Container {
                kind: Kind::Cards,
                classes: Vec::new(),
                place: None,
                children: cards,
            }),
        }
    }
    let new_ids = host_card_ids(&cards_of(&host));
    let renames = landing
        .map(|at| {
            part_ids
                .iter()
                .enumerate()
                .filter_map(|(k, id)| Some((format!("{slot}:{id}"), new_ids.get(at + k)?.clone())))
                .collect()
        })
        .unwrap_or_default();
    Ok((serialize(&host), renames))
}

/// `ui/windows.toml`'s `text` after Ungroup of slot `slot`: every card id
/// of `renames` rewritten (old → new), the slot's open card (`slot.<slot>`)
/// dropped, and a card left twice in one window kept once. `None` when
/// nothing changes.
pub fn ungroup_cards(text: &str, renames: &[(String, String)], slot: &str) -> Option<String> {
    let mut doc: DocumentMut = text.parse().ok()?;
    let header = slot_card_id(slot);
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
            let mut seen: Vec<String> = Vec::new();
            let mut i = 0;
            while i < cards.len() {
                let Some(id) = cards.get(i).and_then(|c| c.as_str()).map(str::to_owned) else {
                    i += 1;
                    continue;
                };
                let new = renames
                    .iter()
                    .find(|(old, _)| *old == id)
                    .map(|(_, new)| new.clone());
                let now = new.clone().unwrap_or(id.clone());
                if id == header || seen.contains(&now) {
                    cards.remove(i);
                    changed = true;
                    continue;
                }
                if let Some(new) = new
                    && let Some(card) = cards.get_mut(i)
                {
                    let decor = card.decor().clone();
                    let mut value = Value::from(new.as_str());
                    *value.decor_mut() = decor;
                    *card = value;
                    changed = true;
                }
                seen.push(now);
                i += 1;
            }
            if changed && let Some(first) = cards.get_mut(0) {
                first.decor_mut().set_prefix("");
            }
        }
    }
    changed.then(|| doc.to_string())
}
