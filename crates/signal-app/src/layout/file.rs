//! The layout read from and written to `ui/windows.toml`.

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

use super::{KINDS, LAYERS, Layout, LayoutWindow, SCALE_RANGE, ViewState, WindowView, is_card_id};

/// The layout of screen configuration `key` in `ui/windows.toml`'s `text`:
/// `Ok(None)` when it has none (the default state), `Err` with the reason
/// when the file or the entry does not read (also the default state, and
/// the reason is told).
pub fn read_layout(text: &str, key: &str) -> Result<Option<Layout>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let doc = text
        .parse::<DocumentMut>()
        .map_err(|e| format!("not valid TOML ({})", e.to_string().trim()))?;
    let Some(entry) = doc
        .get("layout")
        .and_then(Item::as_table_like)
        .and_then(|t| t.get(key))
    else {
        return Ok(None);
    };
    let windows = entry
        .as_table_like()
        .and_then(|t| t.get("windows"))
        .and_then(Item::as_array_of_tables)
        .ok_or_else(|| format!("layout \"{key}\": needs [[layout.\"…\".windows]]"))?;
    let mut layout = Layout::default();
    for (n, table) in windows.iter().enumerate() {
        let bad = |reason: &str| format!("layout \"{key}\": window {}: {reason}", n + 1);
        for (name, _) in table.iter() {
            if !matches!(
                name,
                "view"
                    | "screen"
                    | "x"
                    | "y"
                    | "width"
                    | "height"
                    | "cards"
                    | "fullscreen"
                    | "layer"
                    // Written before the board had one arrangement (2026-10-30): read, ignored.
                    | "arrange"
                    | "hidden"
                    | "zoom"
                    | "scale"
            ) {
                return Err(bad(&format!("unknown key '{name}'")));
            }
        }
        let number = |name: &str| {
            let item = table.get(name);
            item.and_then(Item::as_float)
                .or_else(|| item.and_then(Item::as_integer).map(|i| i as f64))
                .filter(|v| v.is_finite() && v.abs() <= 1e7)
                .ok_or_else(|| bad(&format!("`{name}` must be a number")))
        };
        let view = table
            .get("view")
            .and_then(Item::as_str)
            .and_then(WindowView::from_name)
            .ok_or_else(|| bad("`view` must be \"main\", \"schematic\" or \"panel\""))?;
        let screen = table
            .get("screen")
            .and_then(Item::as_integer)
            .and_then(|i| usize::try_from(i).ok())
            .ok_or_else(|| bad("`screen` must be a screen's index"))?;
        let (width, height) = (number("width")?, number("height")?);
        if width <= 0.0 || height <= 0.0 {
            return Err(bad("`width` and `height` must be positive"));
        }
        let cards = match table.get("cards") {
            None => Vec::new(),
            Some(item) => item
                .as_array()
                .and_then(|list| {
                    list.iter()
                        .map(|c| c.as_str().filter(|c| is_card_id(c)).map(str::to_owned))
                        .collect::<Option<Vec<String>>>()
                })
                .ok_or_else(|| bad("`cards` must be a list of card ids"))?,
        };
        let fullscreen = match table.get("fullscreen") {
            None => false,
            Some(item) => item
                .as_bool()
                .ok_or_else(|| bad("`fullscreen` must be true or false"))?,
        };
        let state = read_state(table).map_err(|reason| bad(&reason))?;
        layout.windows.push(LayoutWindow {
            view,
            screen,
            x: number("x")?,
            y: number("y")?,
            width,
            height,
            cards,
            fullscreen,
            state,
        });
    }
    Ok(Some(layout))
}

/// A window table's view state (ADR 0047 §3, §5): each key absent is its
/// default; a value outside its set is an error, as any bad key is.
fn read_state(table: &Table) -> Result<ViewState, String> {
    let word = |name: &str, allowed: &[&str]| -> Result<Option<String>, String> {
        match table.get(name) {
            None => Ok(None),
            Some(item) => item
                .as_str()
                .filter(|v| allowed.contains(v))
                .map(|v| Some(v.to_owned()))
                .ok_or_else(|| format!("`{name}` must be one of {}", allowed.join(", "))),
        }
    };
    let hidden = match table.get("hidden") {
        None => Vec::new(),
        Some(item) => {
            let list = item
                .as_array()
                .and_then(|list| {
                    list.iter()
                        .map(|k| k.as_str().filter(|k| KINDS.contains(k)))
                        .collect::<Option<Vec<&str>>>()
                })
                .ok_or_else(|| format!("`hidden` must be a list of {}", KINDS.join(", ")))?;
            KINDS
                .iter()
                .filter(|k| list.contains(k))
                .map(|k| (*k).to_owned())
                .collect()
        }
    };
    let whole = word("zoom", &["whole"])?.is_some();
    let scale = match table.get("scale") {
        None => None,
        Some(item) => Some(
            item.as_float()
                .or_else(|| item.as_integer().map(|i| i as f64))
                .filter(|s| s.is_finite() && *s >= SCALE_RANGE.0 && *s <= SCALE_RANGE.1)
                .ok_or_else(|| {
                    format!(
                        "`scale` must be a number from {} to {}",
                        SCALE_RANGE.0, SCALE_RANGE.1
                    )
                })?,
        ),
    };
    Ok(ViewState {
        layer: word("layer", &LAYERS)?.filter(|l| l != LAYERS[2]),
        hidden,
        whole: whole && scale.is_none(),
        scale,
    })
}

/// `state`'s keys in a window table, only those not at their default.
fn write_state(table: &mut Table, state: &ViewState) {
    if let Some(layer) = &state.layer {
        table.insert("layer", value(layer.as_str()));
    }
    if !state.hidden.is_empty() {
        let hidden: toml_edit::Array = state.hidden.iter().map(String::as_str).collect();
        table.insert("hidden", value(hidden));
    }
    if state.whole {
        table.insert("zoom", value("whole"));
    }
    if let Some(scale) = state.scale {
        // Two decimals: a scale is a view, not a measure.
        table.insert("scale", value((scale * 100.0).round() / 100.0));
    }
}

/// `ui/windows.toml`'s `text` with screen configuration `key`'s layout set
/// to `layout` (removed with `None`, as Reset Layout does); every other
/// key's entry, and the file's comments, are kept as they were.
pub fn write_layout(text: &str, key: &str, layout: Option<&Layout>) -> Result<String, String> {
    if layout.is_none() && read_layout(text, key).is_ok_and(|l| l.is_none()) {
        return Ok(text.to_owned());
    }
    let mut doc = text
        .parse::<DocumentMut>()
        .map_err(|e| format!("not valid TOML ({})", e.to_string().trim()))?;
    if text.trim().is_empty() {
        doc.decor_mut().set_prefix(
            "# Signal.app's windows on each screen configuration (ADR 0032): presentation\n\
             # only. Written by the app; Window > Reset Layout removes the current entry.\n",
        );
    }
    if !doc.contains_key("layout") {
        let mut table = Table::new();
        table.set_implicit(true);
        doc.insert("layout", Item::Table(table));
    }
    let layouts = doc
        .get_mut("layout")
        .and_then(Item::as_table_mut)
        .ok_or("`layout` is not a table")?;
    match layout {
        None => {
            layouts.remove(key);
        }
        Some(layout) => {
            let mut windows = ArrayOfTables::new();
            for window in &layout.windows {
                let mut table = Table::new();
                table.insert("view", value(window.view.name()));
                table.insert("screen", value(i64::try_from(window.screen).unwrap_or(0)));
                for (name, number) in [
                    ("x", window.x),
                    ("y", window.y),
                    ("width", window.width),
                    ("height", window.height),
                ] {
                    table.insert(name, points(number));
                }
                if window.view != WindowView::Schematic {
                    let cards: toml_edit::Array = window.cards.iter().map(String::as_str).collect();
                    table.insert("cards", value(cards));
                }
                if window.fullscreen {
                    table.insert("fullscreen", value(true));
                }
                write_state(&mut table, &window.state);
                windows.push(table);
            }
            let mut entry = Table::new();
            entry.set_implicit(true);
            entry.insert("windows", Item::ArrayOfTables(windows));
            layouts.insert(key, Item::Table(entry));
        }
    }
    Ok(doc.to_string())
}

/// A number of points: whole ones written as integers.
fn points(number: f64) -> Item {
    if number.fract() == 0.0 && number.abs() <= 1e7 {
        value(number as i64)
    } else {
        value(number)
    }
}
