//! The screens a layout is kept for.

/// A monitor as tao reports it: its name (on macOS "Monitor #<model>", the
/// monitor's type), size and top-left corner in physical pixels, and its
/// scale factor.
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    /// Its name.
    pub name: String,
    /// Its width, in pixels.
    pub width: u32,
    /// Its height, in pixels.
    pub height: u32,
    /// Points to pixels.
    pub scale: f64,
    /// Its left edge, in pixels (tao: the corner in points times its scale).
    pub x: i32,
    /// Its top edge, in pixels.
    pub y: i32,
}

/// A screen in points (the desktop's coordinates, from the main screen's
/// top left).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// Its left edge.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// What [`Screen::visible`] leaves out at the top of every screen, in
/// points: the menu bar (macOS shows it on each screen; 37 points on a
/// display with a camera notch). tao reports no visible frame and the
/// Dock's place is not known, so only the menu bar is left out.
pub const MENU_BAR_INSET: f64 = 40.0;

/// A window's title bar, in points: a frame is its content and this.
pub const TITLE_BAR: f64 = 28.0;

impl Screen {
    /// Its visible area: `(x, y, width, height)` below the menu bar.
    pub fn visible(&self) -> (f64, f64, f64, f64) {
        let inset = MENU_BAR_INSET.min(self.height / 2.0);
        (self.x, self.y + inset, self.width, self.height - inset)
    }

    pub(super) fn contains(&self, (x, y): (f64, f64)) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

/// The connected screens: their key, the screens in the key's order, and
/// which is the main one (with the menu bar).
#[derive(Clone, Debug, PartialEq)]
pub struct Screens {
    /// [`screen_key`] of them.
    pub key: String,
    /// In the key's order, in points.
    pub screens: Vec<Screen>,
    /// The main screen's index in `screens`.
    pub primary: usize,
}

/// The key of a screen configuration: each monitor's name, size in pixels,
/// scale factor and top-left corner in pixels, by position (left to right,
/// then top to bottom), joined by ` | `. For example
/// `Monitor #41234 3840x2160@2 +0+0 | Monitor #16711 2560x1440@1 -2560+0`.
/// Another resolution, scale, arrangement or monitor is another key.
pub fn screen_key(monitors: &[Monitor]) -> String {
    if monitors.is_empty() {
        return "no screen".to_owned();
    }
    order(monitors)
        .iter()
        .filter_map(|&i| monitors.get(i))
        .map(|m| {
            format!(
                "{} {}x{}@{} {:+}{:+}",
                m.name.trim(),
                m.width,
                m.height,
                m.scale,
                m.x,
                m.y
            )
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The monitors' indices in the key's order.
fn order(monitors: &[Monitor]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..monitors.len()).collect();
    order.sort_by_key(|&i| monitors.get(i).map(|m| (m.x, m.y, m.name.clone())));
    order
}

/// The screens of `monitors`, `primary` the main one's index among them.
pub fn screens_of(monitors: &[Monitor], primary: Option<usize>) -> Screens {
    let order = order(monitors);
    let screens = order
        .iter()
        .filter_map(|&i| monitors.get(i))
        .map(|m| {
            let scale = if m.scale > 0.0 { m.scale } else { 1.0 };
            Screen {
                x: f64::from(m.x) / scale,
                y: f64::from(m.y) / scale,
                width: f64::from(m.width) / scale,
                height: f64::from(m.height) / scale,
            }
        })
        .collect();
    Screens {
        key: screen_key(monitors),
        screens,
        primary: primary
            .and_then(|p| order.iter().position(|&i| i == p))
            .unwrap_or(0),
    }
}

impl Screens {
    /// The screen at `index`, else the main one; `None` without screens.
    pub fn get(&self, index: usize) -> Option<&Screen> {
        self.screens
            .get(index)
            .or_else(|| self.screens.get(self.primary))
            .or_else(|| self.screens.first())
    }

    /// The screen holding the point `at`, else the main one's index.
    pub fn at(&self, at: (f64, f64)) -> usize {
        self.screens
            .iter()
            .position(|s| s.contains(at))
            .unwrap_or(self.primary)
    }
}
