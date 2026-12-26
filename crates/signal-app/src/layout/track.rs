//! A window's moves followed until they settle.

use std::time::{Duration, Instant};

/// How many polls in a row must see another screen configuration before
/// it is taken (displays reconfiguring, waking, or reporting a scale of 1
/// for a moment list otherwise).
pub const KEY_POLLS: u32 = 3;

/// After a layout is applied, or the screens were unsettled, the windows'
/// moves and resizes for this long are the system's (placing,
/// constraining, migrating windows), not the person's.
pub const GUARD: Duration = Duration::from_secs(2);

/// How long the layout stays unchanged before it is written.
pub const SETTLE: Duration = Duration::from_secs(1);

/// What changed a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// It moved or was resized (also by the system).
    Geometry,
    /// A window opened or closed, or a card moved: always the person's.
    Structure,
}

/// What a poll of the screens leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    /// The same configuration.
    Same,
    /// Another one (or none listed), not yet taken: nothing is applied and
    /// nothing is written meanwhile.
    Waiting,
    /// Another configuration, seen [`KEY_POLLS`] times in a row: its layout
    /// applies.
    Switch,
}

/// When the layout is written (ADR 0032), without a window: the screen
/// configuration's key, taken only once it is stable; the person's changes
/// since the last write; and the guard that tells the system's own moves
/// from the person's. A change while the screens are unsettled is never
/// written, under either key, so a screen unplugged, asleep or
/// reconfiguring never overwrites the layout it had.
#[derive(Clone, Debug)]
pub struct Tracker {
    pub(super) key: String,
    candidate: Option<(String, u32)>,
    changed: Option<Instant>,
    guard_until: Instant,
    /// The last poll that saw the stable configuration.
    confirmed: Option<Instant>,
}

impl Tracker {
    /// On screen configuration `key`, a layout just applied at `now`.
    pub fn new(key: &str, now: Instant) -> Tracker {
        Tracker {
            key: key.to_owned(),
            candidate: None,
            changed: None,
            guard_until: now + GUARD,
            confirmed: Some(now),
        }
    }

    /// The configuration taken.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// A layout was applied at `now`: what it was is what is written, and
    /// the system's moves of its windows follow.
    pub fn applied(&mut self, now: Instant) {
        self.changed = None;
        self.guard_until = now + GUARD;
    }

    /// A window changed at `now`; whether it counts as the person's: a
    /// move or resize under the guard does not, and nothing does while the
    /// screens are unsettled.
    pub fn change(&mut self, now: Instant, change: Change) -> bool {
        if self.candidate.is_some() || (change == Change::Geometry && now < self.guard_until) {
            return false;
        }
        self.changed = Some(now);
        true
    }

    /// A poll at `now` listed the screens of `key` (`None`: no screen
    /// listed, as while every display sleeps).
    pub fn screens(&mut self, now: Instant, key: Option<&str>) -> Seen {
        let Some(key) = key else {
            self.unsettled(now);
            return Seen::Waiting;
        };
        if key == self.key {
            if self.candidate.take().is_some() {
                // Back as it was: the windows may move back too.
                self.guard_until = now + GUARD;
            }
            self.confirmed = Some(now);
            return Seen::Same;
        }
        self.unsettled(now);
        let count = match &self.candidate {
            Some((seen, n)) if seen == key => n + 1,
            _ => 1,
        };
        if count >= KEY_POLLS {
            self.key = key.to_owned();
            self.candidate = None;
            self.confirmed = Some(now);
            Seen::Switch
        } else {
            self.candidate = Some((key.to_owned(), count));
            Seen::Waiting
        }
    }

    /// The screens are not as taken: what changed since is dropped, and
    /// the windows' moves for a while are the system's.
    fn unsettled(&mut self, now: Instant) {
        self.changed = None;
        self.confirmed = None;
        self.guard_until = now + GUARD;
    }

    /// Whether to write now: a change of the person's is pending, the
    /// screens are settled, and it has settled (a poll after it saw the
    /// same screens, and [`SETTLE`] passed); `force` (Quit, opening another
    /// project) does not wait for it to settle, but still writes nothing
    /// of the system's.
    pub fn due(&self, now: Instant, force: bool) -> bool {
        let Some(at) = self.changed else {
            return false;
        };
        if self.candidate.is_some() {
            return false;
        }
        force
            || (self.confirmed.is_some_and(|c| c >= at)
                && now.saturating_duration_since(at) >= SETTLE)
    }

    /// When the change pending was made.
    pub fn pending(&self) -> Option<Instant> {
        self.changed
    }

    /// The layout as it was at `asked` was written: a later change stays
    /// pending.
    pub fn written(&mut self, asked: Instant) {
        if self.changed.is_some_and(|at| at <= asked) {
            self.changed = None;
        }
    }

    /// The write asked at `asked` failed at `now`: tried again once
    /// settled anew (unless a later change is pending already).
    pub fn failed(&mut self, asked: Instant, now: Instant) {
        if self.changed.is_some_and(|at| at <= asked) {
            self.changed = Some(now);
        }
    }
}
