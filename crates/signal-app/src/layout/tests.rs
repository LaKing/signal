use std::time::{Duration, Instant};

use super::file::{read_layout, write_layout};
use super::screens::{MENU_BAR_INSET, Monitor, Screen, Screens, TITLE_BAR, screen_key, screens_of};
use super::track::{Change, GUARD, Seen, Tracker};
use super::{
    CardMove, DEFAULT_SIZE, Layout, LayoutWindow, MIN_SIZE, Placement, ViewState, WindowView,
    at_point, centred, default_layout, fit_height, held, holder, labels, move_card, place, record,
    similar,
};

fn monitor(name: &str, size: (u32, u32), scale: f64, at: (i32, i32)) -> Monitor {
    Monitor {
        name: name.to_owned(),
        width: size.0,
        height: size.1,
        scale,
        x: at.0,
        y: at.1,
    }
}

fn desk() -> Vec<Monitor> {
    vec![
        monitor("Monitor #41234", (3024, 1964), 2.0, (0, 0)),
        monitor("Monitor #16711", (2560, 1440), 1.0, (-2560, -200)),
    ]
}

/// ADR 0032: the key names each screen's type, resolution, scale and
/// place, by position; any change is another key.
#[test]
fn the_key_describes_the_screens() {
    let key = screen_key(&desk());
    assert_eq!(
        key,
        "Monitor #16711 2560x1440@1 -2560-200 | Monitor #41234 3024x1964@2 +0+0"
    );
    let mut reversed = desk();
    reversed.reverse();
    assert_eq!(screen_key(&reversed), key, "the order tao lists them in");
    let mut other = desk();
    other[1].width = 1920;
    assert_ne!(screen_key(&other), key, "another resolution");
    other = desk();
    other[1].name = "Monitor #9".to_owned();
    assert_ne!(screen_key(&other), key, "another monitor");
    other = desk();
    other[1].x = 3024;
    assert_ne!(screen_key(&other), key, "another arrangement");
    assert_ne!(screen_key(&desk()[..1]), key, "a screen missing");
    other = desk();
    other[0].scale = 1.5;
    assert_ne!(screen_key(&other), key, "another scale");
    assert_eq!(screen_key(&[]), "no screen");

    let screens = screens_of(&desk(), Some(0));
    assert_eq!(screens.primary, 1, "the built-in, second by position");
    assert_eq!(
        screens.screens,
        [
            Screen {
                x: -2560.0,
                y: -200.0,
                width: 2560.0,
                height: 1440.0
            },
            Screen {
                x: 0.0,
                y: 0.0,
                width: 1512.0,
                height: 982.0
            }
        ]
    );
}

/// ADR 0032: the default is one main window on the main screen, centred
/// in its visible area and no larger, holding every card.
#[test]
fn the_default_is_one_main_window_on_the_main_screen() {
    let screens = screens_of(&desk(), Some(0));
    let layout = default_layout(&screens, Some((900.0, 640.0)));
    assert_eq!(layout.windows.len(), 1);
    let main = &layout.windows[0];
    assert_eq!(main.view, WindowView::Main);
    assert_eq!(main.screen, 1);
    assert!(main.cards.is_empty());
    assert_eq!((main.width, main.height), (900.0, 640.0));
    assert_eq!(main.x, 306.0);
    let big = default_layout(&screens, Some((4000.0, 3000.0)));
    let placed = place(&big.windows[0], &screens);
    assert_eq!(placed.width, 1512.0);
    assert_eq!(placed.height, 982.0 - MENU_BAR_INSET - TITLE_BAR);
    assert_eq!((placed.x, placed.y), (0.0, MENU_BAR_INSET));
    let none = default_layout(&screens_of(&[], None), None);
    assert_eq!(
        (none.windows[0].width, none.windows[0].height),
        DEFAULT_SIZE
    );
}

fn window(view: WindowView, screen: usize, at: (f64, f64), size: (f64, f64)) -> LayoutWindow {
    LayoutWindow {
        view,
        screen,
        x: at.0,
        y: at.1,
        width: size.0,
        height: size.1,
        cards: Vec::new(),
        fullscreen: false,
        state: ViewState::default(),
    }
}

/// ADR 0032: a window opens where it was on its screen; one partly off
/// it, or larger than it, is kept inside its visible area; a screen
/// index the configuration does not have is the main screen.
#[test]
fn a_window_is_placed_inside_its_screen() {
    let screens = screens_of(&desk(), Some(0));
    let left = window(WindowView::Panel, 0, (100.0, 300.0), (800.0, 600.0));
    assert_eq!(
        place(&left, &screens),
        Placement {
            x: -2460.0,
            y: 100.0,
            width: 800.0,
            height: 600.0
        }
    );
    let off = window(WindowView::Panel, 1, (1400.0, -30.0), (800.0, 600.0));
    assert_eq!(
        place(&off, &screens),
        Placement {
            x: 712.0,
            y: MENU_BAR_INSET,
            width: 800.0,
            height: 600.0
        }
    );
    let lost = window(WindowView::Schematic, 7, (10.0, 50.0), (400.0, 300.0));
    assert_eq!(
        place(&lost, &screens),
        Placement {
            x: 10.0,
            y: 50.0,
            width: 400.0,
            height: 300.0
        },
        "on the main screen"
    );
    // Recorded on the screen holding its centre, from that screen's corner.
    let again = record(
        WindowView::Panel,
        vec!["kick".to_owned()],
        (-2460.0, 100.4),
        (800.0, 600.0),
        &screens,
    );
    assert_eq!(
        again,
        LayoutWindow {
            cards: vec!["kick".to_owned()],
            ..left
        }
    );
    let main = record(
        WindowView::Main,
        Vec::new(),
        (10.0, 50.0),
        (400.0, 300.0),
        &screens,
    );
    assert_eq!(main.screen, 1);
    let nowhere = record(
        WindowView::Main,
        Vec::new(),
        (9000.0, 50.0),
        (400.0, 300.0),
        &screens,
    );
    assert_eq!(nowhere.screen, 1, "off every screen: the main one");
}

fn cards(list: &[&str]) -> Vec<String> {
    list.iter().map(|c| (*c).to_owned()).collect()
}

/// ADR 0032: a card moves between windows: a panel window holds it, the
/// main window shows the rest, a new panel window holds the card moved
/// into it, a schematic takes none.
#[test]
fn cards_move_between_windows() {
    let screens = screens_of(&desk(), Some(0));
    let mut layout = default_layout(&screens, None);
    layout
        .windows
        .push(window(WindowView::Schematic, 0, (0.0, 0.0), (900.0, 700.0)));
    let fresh = window(WindowView::Panel, 0, (1000.0, 100.0), (400.0, 300.0));
    assert!(move_card(&mut layout, "kick", CardMove::New(fresh)));
    assert_eq!(layout.windows.len(), 3);
    assert_eq!(layout.windows[2].view, WindowView::Panel);
    assert_eq!(held(&layout), ["kick"]);
    assert!(move_card(&mut layout, "output", CardMove::Into(2)));
    assert!(move_card(&mut layout, "scope", CardMove::Into(2)));
    assert_eq!(layout.windows[2].cards, cards(&["kick", "output", "scope"]));
    assert!(
        !move_card(&mut layout, "scope", CardMove::Into(2)),
        "already there"
    );
    // Back to the main window.
    assert!(move_card(&mut layout, "kick", CardMove::Into(0)));
    assert_eq!(held(&layout), ["output", "scope"]);
    let unchanged = layout.clone();
    assert!(
        !move_card(&mut layout, "scope", CardMove::Into(1)),
        "a schematic"
    );
    assert!(!move_card(&mut layout, "scope", CardMove::Into(9)));
    assert!(!move_card(&mut layout, "a b", CardMove::Into(2)));
    assert_eq!(layout, unchanged);
}

fn seconds(start: Instant, s: f64) -> Instant {
    start + Duration::from_secs_f64(s)
}

/// Review 1: a screen unplugged: macOS migrates the windows (moves),
/// the next polls see another key; nothing is written, under the old
/// key or the new, and the new one applies after KEY_POLLS polls.
#[test]
fn an_unplugged_screen_never_overwrites_its_layout() {
    let t = Instant::now();
    let mut tracker = Tracker::new("A | B", t);
    // The person moves a window, settled and written.
    assert!(tracker.change(seconds(t, 5.0), Change::Geometry));
    assert_eq!(tracker.screens(seconds(t, 5.5), Some("A | B")), Seen::Same);
    assert!(!tracker.due(seconds(t, 5.6), false), "not settled yet");
    assert_eq!(tracker.screens(seconds(t, 6.5), Some("A | B")), Seen::Same);
    assert!(tracker.due(seconds(t, 6.5), false));
    tracker.written(seconds(t, 6.5));
    assert!(!tracker.due(seconds(t, 6.6), true));
    // Unplugged at 10: the system's migration moves, then the polls.
    assert!(
        tracker.change(seconds(t, 10.05), Change::Geometry),
        "not known yet"
    );
    assert_eq!(tracker.screens(seconds(t, 10.5), Some("A")), Seen::Waiting);
    assert!(
        !tracker.due(seconds(t, 12.0), true),
        "the migration is dropped"
    );
    assert!(!tracker.change(seconds(t, 10.6), Change::Geometry));
    assert!(
        !tracker.change(seconds(t, 10.7), Change::Structure),
        "unsettled"
    );
    assert_eq!(tracker.screens(seconds(t, 11.5), Some("A")), Seen::Waiting);
    assert_eq!(tracker.screens(seconds(t, 12.5), Some("A")), Seen::Switch);
    assert_eq!(tracker.key(), "A");
    tracker.applied(seconds(t, 12.5));
    assert!(!tracker.due(seconds(t, 20.0), true), "nothing to write");
    // An unsettled poll before the settle: the change is dropped too.
    assert!(tracker.change(seconds(t, 30.0), Change::Structure));
    assert_eq!(
        tracker.screens(seconds(t, 30.5), Some("A | C")),
        Seen::Waiting
    );
    assert!(!tracker.due(seconds(t, 32.0), true));
}

/// Review 2: a key that comes and goes within the debounce does
/// nothing; no screen listed (asleep) waits; a new key must be the same
/// for KEY_POLLS polls in a row.
#[test]
fn the_key_is_taken_only_once_stable() {
    let t = Instant::now();
    let mut tracker = Tracker::new("A@2 | B@1", t);
    // A scale of 1 for a moment, then back.
    assert_eq!(
        tracker.screens(seconds(t, 1.0), Some("A@1 | B@1")),
        Seen::Waiting
    );
    assert_eq!(
        tracker.screens(seconds(t, 2.0), Some("A@1 | B@1")),
        Seen::Waiting
    );
    assert_eq!(
        tracker.screens(seconds(t, 3.0), Some("A@2 | B@1")),
        Seen::Same
    );
    assert_eq!(tracker.key(), "A@2 | B@1");
    // Two candidates alternating never reach KEY_POLLS.
    for (i, key) in ["A", "B", "A", "B", "A"].into_iter().enumerate() {
        assert_eq!(
            tracker.screens(seconds(t, 4.0 + i as f64), Some(key)),
            Seen::Waiting
        );
    }
    assert_eq!(
        tracker.screens(seconds(t, 10.0), Some("A@2 | B@1")),
        Seen::Same
    );
    // Every display asleep: no screen listed, for as long as it lasts.
    for i in 0..100 {
        assert_eq!(
            tracker.screens(seconds(t, 11.0 + f64::from(i)), None),
            Seen::Waiting
        );
    }
    assert_eq!(tracker.key(), "A@2 | B@1");
    // Awake: the same key, nothing applied; the windows moving back
    // are the system's.
    assert_eq!(
        tracker.screens(seconds(t, 111.0), Some("A@2 | B@1")),
        Seen::Same
    );
    assert!(!tracker.change(seconds(t, 111.5), Change::Geometry));
    assert!(!tracker.due(seconds(t, 120.0), true));
    // A new key, KEY_POLLS times in a row (empty polls between reset nothing).
    assert_eq!(tracker.screens(seconds(t, 200.0), Some("A")), Seen::Waiting);
    assert_eq!(tracker.screens(seconds(t, 201.0), Some("A")), Seen::Waiting);
    assert_eq!(tracker.screens(seconds(t, 202.0), Some("A")), Seen::Switch);
}

/// Review 3, 4: the guard is per event: the system's moves just after
/// an apply are never written, even by Quit (force); the person's
/// later moves, and a structure change at any time, are.
#[test]
fn the_guard_ignores_only_the_system_s_moves() {
    let t = Instant::now();
    let mut tracker = Tracker::new("A", t);
    assert!(!tracker.change(seconds(t, 0.1), Change::Geometry));
    assert!(
        !tracker.due(seconds(t, 0.2), true),
        "Quit at once writes nothing"
    );
    assert!(
        tracker.change(seconds(t, 0.5), Change::Structure),
        "a window opened"
    );
    assert!(tracker.due(seconds(t, 0.6), true), "Quit writes it");
    tracker.written(seconds(t, 0.6));
    assert!(tracker.change(seconds(t, GUARD.as_secs_f64() + 0.1), Change::Geometry));
    assert_eq!(tracker.screens(seconds(t, 3.0), Some("A")), Seen::Same);
    assert!(tracker.due(seconds(t, 3.2), false));
    // A change made while the write was under way stays pending; a
    // failed write is tried again once settled anew.
    let asked = seconds(t, 3.2);
    assert!(tracker.change(seconds(t, 3.3), Change::Geometry));
    tracker.written(asked);
    assert_eq!(tracker.pending(), Some(seconds(t, 3.3)));
    tracker.failed(seconds(t, 3.4), seconds(t, 5.0));
    assert_eq!(tracker.pending(), Some(seconds(t, 5.0)));
    assert_eq!(tracker.screens(seconds(t, 5.5), Some("A")), Seen::Same);
    assert!(!tracker.due(seconds(t, 5.6), false));
    assert_eq!(tracker.screens(seconds(t, 6.5), Some("A")), Seen::Same);
    assert!(tracker.due(seconds(t, 6.5), false));
}

/// The owner's three screens (2026-10-22): 3840x2160 at scale 1 side by
/// side, x up to 11520.
fn three() -> Screens {
    let m = |name: &str, x| monitor(name, (3840, 2160), 1.0, (x, 0));
    screens_of(
        &[
            m("Monitor #41253", 3840),
            m("Monitor #41252", 7680),
            m("Monitor #41253", 0),
        ],
        Some(2),
    )
}

/// Review 6: placement on three same-scale screens at large
/// coordinates; the y axis is tao's (top left of the main screen, down),
/// so the window at y = 1740 of the owner's file is near the bottom of
/// screen 1, not flipped.
#[test]
fn three_screens_side_by_side() {
    let screens = three();
    assert_eq!(
        screens.key,
        "Monitor #41253 3840x2160@1 +0+0 | Monitor #41253 3840x2160@1 +3840+0 | Monitor #41252 3840x2160@1 +7680+0"
    );
    assert_eq!(screens.primary, 0);
    assert_eq!(screens.at((11519.0, 2159.0)), 2);
    assert_eq!(screens.at((7680.0, 0.0)), 2);
    assert_eq!(screens.at((3839.9, 100.0)), 0);
    assert_eq!(
        screens.at((20000.0, 100.0)),
        0,
        "off every screen: the main one"
    );
    let owner = window(WindowView::Panel, 0, (705.0, 1740.0), (480.0, 360.0));
    let placed = place(&owner, &screens);
    assert_eq!((placed.x, placed.y), (705.0, 1740.0));
    assert!(
        placed.y + placed.height + TITLE_BAR <= 2160.0,
        "inside, near the bottom"
    );
    // A window cornered near screen 3's bottom-right lies wholly on it.
    let cornered = at_point(
        WindowView::Panel,
        (11400.0, 2100.0),
        (1200.0, 700.0),
        &screens,
    );
    assert_eq!(cornered.screen, 2);
    let p = place(&cornered, &screens);
    assert!(p.x >= 7680.0 && p.x + p.width <= 11520.0, "{p:?}");
    assert!(
        p.y >= MENU_BAR_INSET && p.y + p.height + TITLE_BAR <= 2160.0,
        "{p:?}"
    );
    assert_eq!((p.width, p.height), (1200.0, 700.0), "the card's size");
    assert_eq!(
        (cornered.x, cornered.y),
        (3840.0 - 1200.0, 2160.0 - 700.0 - TITLE_BAR)
    );
}

/// Owner, 2026-10-22: a card's new window takes its size (at least
/// MIN_SIZE), New Panel Window opens centred on the front window's
/// screen, and a window fits its content's height within its screen.
#[test]
fn panel_windows_fit_their_cards() {
    let screens = three();
    let small = at_point(WindowView::Panel, (100.0, 100.0), (50.0, 20.0), &screens);
    assert_eq!((small.width, small.height), MIN_SIZE);
    let new = centred(WindowView::Panel, (600.0, 400.0), 1, &screens);
    assert_eq!(new.screen, 1);
    assert_eq!(new.x, (3840.0 - 600.0) / 2.0);
    assert_eq!(
        new.y,
        MENU_BAR_INSET + ((2160.0 - MENU_BAR_INSET - 400.0 - TITLE_BAR) / 2.0).round()
    );
    assert_eq!(
        centred(WindowView::Panel, (600.0, 400.0), 9, &screens).screen,
        0
    );
    let w = window(WindowView::Panel, 0, (100.0, 1000.0), (600.0, 400.0));
    assert_eq!(fit_height(&w, 700.0, &screens), 700.0);
    assert_eq!(
        fit_height(&w, 5000.0, &screens),
        2160.0 - 1000.0 - TITLE_BAR,
        "not past the screen"
    );
    assert_eq!(fit_height(&w, 10.0, &screens), MIN_SIZE.1);
}

/// Owner, 2026-10-22: "every instrument's surface disappeared": the
/// placeholders and menus name each window; closing a panel window gives
/// its cards back to the main window.
#[test]
fn windows_are_named_and_closing_one_gives_its_cards_back() {
    let screens = three();
    let mut layout = default_layout(&screens, None);
    let a = window(WindowView::Panel, 1, (0.0, 0.0), (600.0, 400.0));
    let b = window(WindowView::Panel, 2, (0.0, 0.0), (600.0, 400.0));
    move_card(&mut layout, "mono-synth", CardMove::New(a));
    move_card(&mut layout, "rhythm-composer", CardMove::New(b));
    layout
        .windows
        .push(window(WindowView::Schematic, 0, (0.0, 0.0), (900.0, 700.0)));
    assert_eq!(
        labels(&layout),
        [
            "Main window",
            "Panel window 1 (screen 2)",
            "Panel window 2 (screen 3)",
            "Schematic window"
        ]
    );
    assert_eq!(holder(&layout, "rhythm-composer"), Some(2));
    assert_eq!(holder(&layout, "tape-echo"), None, "in the main window");
    layout.windows.remove(1);
    assert_eq!(
        held(&layout),
        ["rhythm-composer"],
        "the synth is back in main"
    );
    assert_eq!(holder(&layout, "mono-synth"), None);
    layout.windows.push(LayoutWindow {
        view: WindowView::Main,
        ..window(WindowView::Main, 0, (0.0, 0.0), (9.0, 9.0))
    });
    assert_eq!(labels(&layout)[0], "Main window 1");
    assert_eq!(labels(&layout)[3], "Main window 2");
}

#[test]
fn layouts_a_point_or_two_apart_are_similar() {
    let screens = screens_of(&desk(), Some(0));
    let layout = default_layout(&screens, None);
    let mut moved = layout.clone();
    moved.windows[0].x += 1.5;
    moved.windows[0].height -= 2.0;
    assert!(similar(&layout, &moved));
    moved.windows[0].x += 1.0;
    assert!(!similar(&layout, &moved));
    let mut full = layout.clone();
    full.windows[0].fullscreen = true;
    assert!(!similar(&layout, &full));
    let mut carded = layout.clone();
    carded.windows[0].cards.push("kick".to_owned());
    assert!(!similar(&layout, &carded));
    assert!(!similar(&layout, &Layout::default()));
}

/// ADR 0047 §3, §5: a window's view state (the device view's layer,
/// arrangement and hidden kinds, the plate's scale) is kept with it, its
/// defaults unwritten; what a page says is checked, a bad value in the
/// file is an error as any bad key is.
#[test]
fn a_window_keeps_its_view_state() {
    let screens = screens_of(&desk(), Some(0));
    let mut layout = default_layout(&screens, None);
    let said = ViewState::from_json(&serde_json::json!({
        "layer": "xray", "arrange": "flow", "hidden": ["vector", "events", "colour"], "scale": 1.5625, "zoom": "whole"
    }));
    assert_eq!(said.layer.as_deref(), Some("xray"));
    assert_eq!(
        said.hidden,
        ["events", "vector"],
        "known kinds, in their order"
    );
    assert!(!said.whole, "a scale wins over whole");
    layout.windows[0].state = said.clone();
    let text = write_layout("", &screens.key, Some(&layout)).unwrap();
    assert!(text.contains("layer = \"xray\""), "{text}");
    assert!(text.contains("hidden = [\"events\", \"vector\"]"), "{text}");
    assert!(text.contains("scale = 1.56"), "{text}");
    let read = read_layout(&text, &screens.key).unwrap().unwrap();
    assert_eq!(read.windows[0].state.scale, Some(1.56));
    assert!(
        !text.contains("arrange"),
        "the board has one arrangement: {text}"
    );
    // A file from before (2026-10-30) with `arrange` still reads; the key is dropped when written again.
    let old = text.replace("layer = \"xray\"", "layer = \"xray\"\narrange = \"flow\"");
    assert_eq!(
        read_layout(&old, &screens.key).unwrap().unwrap().windows[0].state,
        read.windows[0].state
    );
    assert_eq!(read.windows[0].state.to_json()["layer"], "xray");
    // The default writes nothing.
    let plain = write_layout("", &screens.key, Some(&default_layout(&screens, None))).unwrap();
    assert!(
        !plain.contains("layer") && !plain.contains("scale"),
        "{plain}"
    );
    assert!(ViewState::from_json(&serde_json::json!({"layer": "x", "scale": 99})).is_default());
    assert!(
        ViewState::from_json(
            &serde_json::json!({"layer": "board", "arrange": "controls", "hidden": []})
        )
        .is_default(),
        "the defaults, said whole, are no state"
    );
    let whole = ViewState::from_json(&serde_json::json!({"zoom": "whole"}));
    assert!(whole.whole);
    let base =
        "[[layout.k.windows]]\nview = \"main\"\nscreen = 0\nx = 0\ny = 0\nwidth = 1\nheight = 1\n";
    for (bad, reason) in [
        ("layer = \"top\"\n", "`layer`"),
        ("hidden = [\"midi\"]\n", "`hidden`"),
        ("scale = 0\n", "`scale`"),
        ("zoom = \"fit\"\n", "`zoom`"),
    ] {
        let error = read_layout(&format!("{base}{bad}"), "k").unwrap_err();
        assert!(error.contains(reason), "{bad}: {error}");
    }
}

/// ADR 0032: `ui/windows.toml` keeps one entry per key; writing one
/// keeps the others (and the comments) as written; Reset removes it.
#[test]
fn the_layout_file_round_trips_per_key() {
    let screens = screens_of(&desk(), Some(0));
    let mut layout = default_layout(&screens, Some((900.0, 640.0)));
    let fresh = window(WindowView::Panel, 0, (100.0, 300.0), (800.0, 600.0));
    move_card(&mut layout, "kick-2", CardMove::New(fresh));
    layout.windows.push(window(
        WindowView::Schematic,
        0,
        (900.0, 0.0),
        (1600.0, 1000.0),
    ));
    let other = "# mine\n[layout.\"Monitor #1 1920x1080@1 +0+0\"]\n# kept\n[[layout.\"Monitor #1 1920x1080@1 +0+0\".windows]]\nview = \"main\"\nscreen = 0\nx = 0\ny = 40\nwidth = 1000\nheight = 700\ncards = []\n";
    let text = write_layout(other, &screens.key, Some(&layout)).unwrap();
    assert!(text.starts_with(other), "{text}");
    assert!(text.contains("view = \"schematic\""), "{text}");
    assert!(text.contains("cards = [\"kick-2\"]"), "{text}");
    assert_eq!(read_layout(&text, &screens.key), Ok(Some(layout.clone())));
    let first = read_layout(&text, "Monitor #1 1920x1080@1 +0+0")
        .unwrap()
        .unwrap();
    assert_eq!(first.windows[0].height, 700.0, "integers read as numbers");
    assert_eq!(read_layout(&text, "Monitor #2 1920x1080@1 +0+0"), Ok(None));
    let reset = write_layout(&text, &screens.key, None).unwrap();
    assert_eq!(reset, other, "reset removes the key's entry only");
    assert_eq!(read_layout("", &screens.key), Ok(None));
    assert_eq!(
        write_layout("", &screens.key, None),
        Ok(String::new()),
        "nothing to remove"
    );
    let new = write_layout("", &screens.key, Some(&layout)).unwrap();
    assert!(new.starts_with("# Signal.app's windows"), "{new}");
    assert_eq!(read_layout(&new, &screens.key), Ok(Some(layout)));

    for (bad, reason) in [
        ("layout = [", "not valid TOML"),
        ("[layout.k]\nwindows = 3\n", "needs [[layout"),
        (
            "[[layout.k.windows]]\nview = \"mixer\"\nscreen = 0\nx = 0\ny = 0\nwidth = 1\nheight = 1\n",
            "`view`",
        ),
        (
            "[[layout.k.windows]]\nview = \"main\"\nscreen = -1\nx = 0\ny = 0\nwidth = 1\nheight = 1\n",
            "`screen`",
        ),
        (
            "[[layout.k.windows]]\nview = \"main\"\nscreen = 0\nx = 0\ny = 0\nwidth = 0\nheight = 1\n",
            "positive",
        ),
        (
            "[[layout.k.windows]]\nview = \"main\"\nscreen = 0\ny = 0\nwidth = 1\nheight = 1\n",
            "`x`",
        ),
        (
            "[[layout.k.windows]]\nview = \"panel\"\nscreen = 0\nx = 0\ny = 0\nwidth = 1\nheight = 1\ncards = [\"a b\"]\n",
            "`cards`",
        ),
        (
            "[[layout.k.windows]]\nview = \"main\"\nscreen = 0\nx = 0\ny = 0\nwidth = 1\nheight = 1\ncolour = 1\n",
            "unknown key 'colour'",
        ),
    ] {
        let error = read_layout(bad, "k").unwrap_err();
        assert!(error.contains(reason), "{bad}: {error}");
    }
}
