//! Several windows over the screens (ADR 0032), without a window: the key
//! that describes the connected screens, the layout of one screen
//! configuration as the project's `ui/windows.toml` holds it, where each
//! window opens (kept inside its screen's visible area), the default state
//! (one main window on the main screen holding every card), and how a
//! panel card moves from one window to another, or to a new one (its
//! context menu).
//!
//! The layout is presentation, as `ui/schematic.toml` is: it changes
//! nothing the project plays. It is project text (rule 4), under a key per
//! screen configuration, so a project carried to another desk, a missing
//! screen, another resolution or another monitor finds no entry for its
//! key and opens in the default state.

use serde_json::Value;

mod file;
mod screens;
#[cfg(test)]
mod tests;
mod track;

pub use file::{read_layout, write_layout};
pub use screens::{MENU_BAR_INSET, Monitor, Screen, Screens, TITLE_BAR, screen_key, screens_of};
pub use track::{Change, GUARD, KEY_POLLS, SETTLE, Seen, Tracker};

/// What a window shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowView {
    /// The app's page (toolbar, tabs, the project's panel, the schematic).
    #[default]
    Main,
    /// The schematic page alone.
    Schematic,
    /// A panel window: the cards of the project's main panel it holds.
    Panel,
}

impl WindowView {
    /// Every view.
    pub const ALL: [WindowView; 3] = [WindowView::Main, WindowView::Schematic, WindowView::Panel];

    /// Its name in `ui/windows.toml`.
    pub fn name(self) -> &'static str {
        match self {
            WindowView::Main => "main",
            WindowView::Schematic => "schematic",
            WindowView::Panel => "panel",
        }
    }

    /// The view named `name`.
    pub fn from_name(name: &str) -> Option<WindowView> {
        WindowView::ALL.into_iter().find(|v| v.name() == name)
    }
}

/// A window of a layout.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutWindow {
    /// What it shows.
    pub view: WindowView,
    /// Its screen, an index in the key's order.
    pub screen: usize,
    /// Its frame's top-left corner from its screen's, in points.
    pub x: f64,
    /// See `x`.
    pub y: f64,
    /// Its content's width, in points.
    pub width: f64,
    /// Its content's height, in points.
    pub height: f64,
    /// The cards a panel window holds (card ids, `ui-controls.md`
    /// "Cards"), membership only: it shows them at their places on the
    /// plate (ADR 0047 §3). A main window shows every card; its list is
    /// kept as read and means nothing.
    pub cards: Vec<String>,
    /// Whether it is full screen (on its screen); its place and size are
    /// then what it returns to.
    pub fullscreen: bool,
    /// What its page shows of the device (ADR 0047 §3, §5): view state,
    /// kept per window.
    pub state: ViewState,
}

/// The layers of the device view (ADR 0047 §5), as `ui/lib/board-view.js` names them.
pub const LAYERS: [&str; 3] = ["plate", "xray", "board"];

/// The signal kinds whose wires may be hidden.
pub const KINDS: [&str; 3] = ["signal", "events", "vector"];

/// A plate's scale is kept within these (`ui/lib/plate.js` `ZOOM_MIN`, `ZOOM_MAX`).
pub const SCALE_RANGE: (f64, f64) = (0.1, 8.0);

/// A window's view state (ADR 0047 §3, §5): the device view's layer and
/// the kinds whose wires are hidden (the schematic's), and the plate's scale (the panel's: `whole`, or a scale
/// set by ⌘+ / ⌘−; neither: fit the width). Presentation only, as the
/// window's place is; each field absent is its default. What the page
/// says is checked here: anything else is left out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewState {
    /// `plate`, `xray` or `board`.
    pub layer: Option<String>,
    /// Of `signal`, `events`, `vector`, in that order.
    pub hidden: Vec<String>,
    /// The plate shown whole (⌘0).
    pub whole: bool,
    /// The plate at this scale (⌘+, ⌘−), within SCALE_RANGE.
    pub scale: Option<f64>,
}

impl ViewState {
    /// The state a page says (`view.state`'s `state`): checked, the rest dropped.
    pub fn from_json(state: &Value) -> ViewState {
        let one_of = |name: &str, allowed: &[&str]| {
            state
                .get(name)
                .and_then(Value::as_str)
                .filter(|v| allowed.contains(v))
                .map(str::to_owned)
        };
        let listed: Vec<&str> = state
            .get("hidden")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let scale = state
            .get("scale")
            .and_then(Value::as_f64)
            .filter(|s| s.is_finite() && *s >= SCALE_RANGE.0 && *s <= SCALE_RANGE.1);
        // A default is no value: it is never written.
        ViewState {
            layer: one_of("layer", &LAYERS).filter(|l| l != LAYERS[2]),
            hidden: KINDS
                .iter()
                .filter(|k| listed.contains(k))
                .map(|k| (*k).to_owned())
                .collect(),
            whole: scale.is_none() && state.get("zoom").and_then(Value::as_str) == Some("whole"),
            scale,
        }
    }

    /// As the page is told it (`signal-view`'s detail).
    pub fn to_json(&self) -> Value {
        let mut out = serde_json::Map::new();
        if let Some(layer) = &self.layer {
            out.insert("layer".into(), Value::from(layer.as_str()));
        }
        out.insert("hidden".into(), Value::from(self.hidden.clone()));
        if self.whole {
            out.insert("zoom".into(), Value::from("whole"));
        }
        if let Some(scale) = self.scale {
            out.insert("scale".into(), Value::from(scale));
        }
        Value::Object(out)
    }

    /// Whether it is the default state (nothing to write).
    pub fn is_default(&self) -> bool {
        self == &ViewState::default()
    }
}

/// One screen configuration's windows, in the order they were opened.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// Its windows.
    pub windows: Vec<LayoutWindow>,
}

/// A main window's size without a Setup's `[window]`, in points.
pub const DEFAULT_SIZE: (f64, f64) = (1200.0, 800.0);

/// The default state: one main window, centred on the main screen and no
/// larger than its visible area, holding every card; `size` is the Setup's
/// `[window]`, when it has one.
pub fn default_layout(screens: &Screens, size: Option<(f64, f64)>) -> Layout {
    let (width, height) = size.unwrap_or(DEFAULT_SIZE);
    let (x, y, width, height) = match screens.get(screens.primary) {
        Some(screen) => {
            let (vx, vy, vw, vh) = screen.visible();
            let width = width.min(vw);
            let height = height.min(vh - TITLE_BAR).max(1.0);
            let x = vx + (vw - width) / 2.0 - screen.x;
            let y = vy + ((vh - height - TITLE_BAR) / 2.0).max(0.0) - screen.y;
            (x.round(), y.round(), width, height)
        }
        None => (0.0, MENU_BAR_INSET, width, height),
    };
    Layout {
        windows: vec![LayoutWindow {
            view: WindowView::Main,
            screen: screens.primary,
            x,
            y,
            width,
            height,
            cards: Vec::new(),
            fullscreen: false,
            state: ViewState::default(),
        }],
    }
}

/// Where a window opens, in the desktop's points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    /// The frame's top-left corner.
    pub x: f64,
    /// See `x`.
    pub y: f64,
    /// The content's width.
    pub width: f64,
    /// The content's height.
    pub height: f64,
}

/// Where `window` opens: on its screen (the main one when the index names
/// none), at its place there, moved (and made smaller only when larger)
/// so that its frame is inside the screen's visible area.
pub fn place(window: &LayoutWindow, screens: &Screens) -> Placement {
    let Some(screen) = screens.get(window.screen) else {
        return Placement {
            x: window.x,
            y: window.y,
            width: window.width,
            height: window.height,
        };
    };
    let (vx, vy, vw, vh) = screen.visible();
    let width = window.width.min(vw).max(1.0);
    let height = window.height.min(vh - TITLE_BAR).max(1.0);
    let x = (screen.x + window.x).clamp(vx, (vx + vw - width).max(vx));
    let y = (screen.y + window.y).clamp(vy, (vy + vh - height - TITLE_BAR).max(vy));
    Placement {
        x,
        y,
        width,
        height,
    }
}

/// A window as the layout records it: `view` with `cards`, its frame's
/// corner `at` and content `size` in the desktop's points, on the screen
/// holding its centre (else the main one); rounded to whole points.
pub fn record(
    view: WindowView,
    cards: Vec<String>,
    at: (f64, f64),
    size: (f64, f64),
    screens: &Screens,
) -> LayoutWindow {
    let centre = (at.0 + size.0 / 2.0, at.1 + size.1 / 2.0);
    let index = screens.at(centre);
    let origin = screens.get(index).map_or((0.0, 0.0), |s| (s.x, s.y));
    LayoutWindow {
        view,
        screen: index,
        x: (at.0 - origin.0).round(),
        y: (at.1 - origin.1).round(),
        width: size.0.round().max(1.0),
        height: size.1.round().max(1.0),
        cards,
        fullscreen: false,
        state: ViewState::default(),
    }
}

/// Whether layouts `a` and `b` are the same but for a few points of place
/// or size (a window the system placed a little off what was asked): the
/// same windows, views, screens and cards.
pub fn similar(a: &Layout, b: &Layout) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() <= 2.0;
    a.windows.len() == b.windows.len()
        && a.windows.iter().zip(&b.windows).all(|(a, b)| {
            a.view == b.view
                && a.fullscreen == b.fullscreen
                && a.screen == b.screen
                && a.cards == b.cards
                && a.state == b.state
                && near(a.x, b.x)
                && near(a.y, b.y)
                && near(a.width, b.width)
                && near(a.height, b.height)
        })
}

/// The smallest window opened for cards, in points.
pub const MIN_SIZE: (f64, f64) = (320.0, 160.0);

/// A window of `view` and content `size` with its frame's top-left corner
/// at `at` (in the desktop's points), on the screen holding
/// that point, moved (and made smaller only when larger) to lie wholly in
/// its visible area.
pub fn at_point(
    view: WindowView,
    at: (f64, f64),
    size: (f64, f64),
    screens: &Screens,
) -> LayoutWindow {
    let index = screens.at(at);
    let width = size.0.max(MIN_SIZE.0);
    let height = size.1.max(MIN_SIZE.1);
    let Some(screen) = screens.get(index) else {
        return LayoutWindow {
            view,
            screen: 0,
            x: at.0,
            y: at.1,
            width,
            height,
            cards: Vec::new(),
            fullscreen: false,
            state: ViewState::default(),
        };
    };
    let wanted = LayoutWindow {
        view,
        screen: index,
        x: at.0 - screen.x,
        y: at.1 - screen.y,
        width,
        height,
        cards: Vec::new(),
        fullscreen: false,
        state: ViewState::default(),
    };
    let placed = place(&wanted, screens);
    LayoutWindow {
        x: (placed.x - screen.x).round(),
        y: (placed.y - screen.y).round(),
        width: placed.width.round(),
        height: placed.height.round(),
        ..wanted
    }
}

/// A window of `view` and content `size`, centred in the visible area of
/// screen `screen` (the main one when it names none).
pub fn centred(
    view: WindowView,
    size: (f64, f64),
    screen: usize,
    screens: &Screens,
) -> LayoutWindow {
    let index = if screen < screens.screens.len() {
        screen
    } else {
        screens.primary
    };
    let Some(s) = screens.get(index) else {
        return at_point(view, (0.0, MENU_BAR_INSET), size, screens);
    };
    let (vx, vy, vw, vh) = s.visible();
    let width = size.0.min(vw);
    let height = size.1.min(vh - TITLE_BAR);
    let corner = (
        vx + (vw - width) / 2.0,
        vy + ((vh - height - TITLE_BAR) / 2.0).max(0.0),
    );
    at_point(view, corner, (width, height), screens)
}

/// The content height a window (laid out as `window`) takes to fit
/// content `height` points high: at least [`MIN_SIZE`]'s, and no lower than
/// its screen's visible area.
pub fn fit_height(window: &LayoutWindow, height: f64, screens: &Screens) -> f64 {
    let room = screens.get(window.screen).map_or(height, |s| {
        let (_, vy, _, vh) = s.visible();
        vy + vh - (s.y + window.y) - TITLE_BAR
    });
    height.max(MIN_SIZE.1).min(room.max(MIN_SIZE.1)).round()
}

/// Each window's name, as the cards' menus and placeholders say it: "Main
/// window" ("Main window 2" when there are several), "Panel window 1
/// (screen 2)", "Schematic window".
pub fn labels(layout: &Layout) -> Vec<String> {
    let mains = layout
        .windows
        .iter()
        .filter(|w| w.view == WindowView::Main)
        .count();
    let (mut main, mut schematic, mut panel) = (0usize, 0usize, 0usize);
    layout
        .windows
        .iter()
        .map(|w| {
            let count = match w.view {
                WindowView::Main => &mut main,
                WindowView::Schematic => &mut schematic,
                WindowView::Panel => &mut panel,
            };
            *count += 1;
            let k = *count;
            match w.view {
                WindowView::Main if mains > 1 => format!("Main window {k}"),
                WindowView::Main => "Main window".to_owned(),
                WindowView::Schematic if k > 1 => format!("Schematic window {k}"),
                WindowView::Schematic => "Schematic window".to_owned(),
                WindowView::Panel => format!("Panel window {k} (screen {})", w.screen + 1),
            }
        })
        .collect()
}

/// The panel window holding `card`, if one does.
pub fn holder(layout: &Layout, card: &str) -> Option<usize> {
    layout
        .windows
        .iter()
        .position(|w| w.view == WindowView::Panel && w.cards.iter().any(|c| c == card))
}

/// Where a card is moved (its menu, a placeholder's Bring back).
#[derive(Clone, Debug, PartialEq)]
pub enum CardMove {
    /// Into window `0` (an index of the layout), at its end.
    Into(usize),
    /// Into a new panel window laid out so.
    New(LayoutWindow),
}

/// The cards panel windows hold: the main windows' panels do not show them.
pub fn held(layout: &Layout) -> Vec<String> {
    layout
        .windows
        .iter()
        .filter(|w| w.view == WindowView::Panel)
        .flat_map(|w| w.cards.iter().cloned())
        .collect()
}

/// Moves `card` to `to`: out of every window that had it, into a panel
/// window (which then holds it) or a main window (which then shows it,
/// placed last). Whether anything changed; a move into a schematic window
/// or a window the layout does not have changes nothing.
pub fn move_card(layout: &mut Layout, card: &str, to: CardMove) -> bool {
    if !is_card_id(card) {
        return false;
    }
    if let CardMove::Into(window) = &to
        && !layout
            .windows
            .get(*window)
            .is_some_and(|w| w.view != WindowView::Schematic)
    {
        return false;
    }
    let before = layout.clone();
    for window in &mut layout.windows {
        window.cards.retain(|c| c != card);
    }
    match to {
        CardMove::Into(window) => {
            if let Some(target) = layout.windows.get_mut(window) {
                target.cards.push(card.to_owned());
            }
        }
        CardMove::New(mut window) => {
            window.view = WindowView::Panel;
            window.cards = vec![card.to_owned()];
            layout.windows.push(window);
        }
    }
    *layout != before
}

/// Whether `id` may be a card's id: the ids `ui/app/lib/cards.js` gives
/// (an `id` attribute, or a heading's slug), letters, digits, `-`, `_`,
/// `.` and `:`, at most 128 bytes.
pub fn is_card_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}
