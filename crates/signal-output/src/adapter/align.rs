//! Where a splice lands: the lag at which both sides sound alike.

use super::{
    ALIGN_CHANNELS, ALIGN_COARSE_BUDGET, AdapterOutput, AdapterState, Crossfade,
    JITTER_STEP_SECONDS, MATCHED, MAX_JITTER_SECONDS, ONE, STOP_PERIODS, frame_of, frames_between,
    to_fixed,
};
use crate::fade::fade_frames;

/// The coarse search's stride for `len` frames and `search + 1` lags: the
/// least `s` with `(search / s + 1) × ⌈len / s⌉` within
/// [`ALIGN_COARSE_BUDGET`].
pub(super) fn coarse_step(len: usize, search: usize) -> usize {
    let mut s = 1;
    while (search / s + 1) * len.div_ceil(s) > ALIGN_COARSE_BUDGET {
        s += 1;
    }
    s
}

/// The normalised correlation of `x` and `y` on every `stride`-th frame:
/// Σ x·y / √(Σx²·Σy²), 0 when either is silent.
fn normalised(x: &[f32], y: &[f32], stride: usize) -> f64 {
    let (mut xy, mut xx, mut yy) = (0.0f32, 0.0f32, 0.0f32);
    for (&p, &q) in x.iter().step_by(stride).zip(y.iter().step_by(stride)) {
        xy += p * q;
        xx += p * p;
        yy += q * q;
    }
    let norm = f64::from(xx) * f64::from(yy);
    if norm > 0.0 {
        f64::from(xy) / norm.sqrt()
    } else {
        0.0
    }
}

impl AdapterOutput {
    /// Starts converting once the ring holds F*: drops what is beyond F*,
    /// clears the history, puts the read position at the first ring frame,
    /// the loop in acquire at the nominal ratio, and fades in. With a
    /// linearised fill, the read position then moves so that fill is F*
    /// (the raw fill at one instant is up to a period off the mean), as far
    /// as this pull of `frames` still has its frames.
    pub(super) fn try_start(&mut self, frames: usize, time_ns: Option<u64>) -> bool {
        let need = self.target.ceil() as usize;
        let have = self.ring_frames();
        if have < need {
            return false;
        }
        // The dropped frames keep their indices: the position counts every
        // frame pushed, as the marks do.
        let dropped = self.discard(have - need);
        let first = self.converter.written().wrapping_add(dropped as u32);
        self.converter.reset(first);
        self.position = u64::from(first) << 32;
        if let Some(fill) = self.linear_fill(time_ns) {
            let half = self.converter.spec().half() as f64;
            let most = need as f64 - frames as f64 * self.nominal_step - half - 2.0;
            // Back into the cleared history (silence) as far as two
            // targets; the history holds more than four.
            let ahead = (fill - self.target).clamp(-2.0 * self.target, most.max(0.0));
            let fixed = (ahead.abs() * ONE as f64).round() as u64;
            self.position = if ahead >= 0.0 {
                self.position.wrapping_add(fixed)
            } else {
                self.position.wrapping_sub(fixed)
            };
        }
        self.step = to_fixed(self.nominal_step);
        let fill = self.linear_fill(time_ns).unwrap_or_else(|| self.raw_fill());
        self.drift.restart(fill - self.target, false);
        self.crossfade = None;
        // The fade-in starts where the signal does: a read position moved
        // back into the cleared history reads silence until it reaches the
        // first frame (the filter's ringing ahead of it stays faded out).
        let before = frames_between(first, frame_of(self.position)) as f64;
        self.fade_wait = (before / self.nominal_step).floor().max(0.0) as usize;
        if self.fade_wait > 0 || self.suspect {
            self.fade.start_out(0);
        } else {
            self.fade.start_in(fade_frames(self.inner.dest_rate));
        }
        self.state = AdapterState::Locking;
        self.starts += 1;
        true
    }

    /// A crossfade from an old head at `old`: 5 ms, or as long as the
    /// available frames serve the old head (a splice starts while at least
    /// J of them are left beyond the pull, so at least that). If not even
    /// `old` is served, the head first moves back to the last position that
    /// is (at most half the taps plus 2 frames), and past its last served
    /// read it reads backwards. `matched`: the heads' material correlates
    /// (an aligned repeat), so the gains sum to 1 rather than their
    /// squares.
    pub(super) fn crossfade_from(&self, old: u64, matched: bool) -> Crossfade {
        let available = self.available();
        let mut old = old;
        let mut serves = self.converter.reads_before(old, self.step, available);
        let mut tries = self.converter.spec().half() + 2;
        while serves == 0 && tries > 0 {
            old = old.wrapping_sub(ONE);
            serves = self.converter.reads_before(old, self.step, available);
            tries -= 1;
        }
        let len = (serves as usize).clamp(1, self.splice_frames);
        Crossfade {
            old,
            at: 0,
            len,
            forward: len,
            matched,
        }
    }

    /// A jump back, aligned: from `back` frames to up to 5 ms further, the
    /// one whose frames best match (normalised correlation) the frames the
    /// old head still plays over the crossfade, so a short crossfade joins
    /// like material (WSOLA's rule). Returns the jump and its correlation.
    /// Bounded by [`best_lag`](AdapterOutput::best_lag), `len` at most
    /// 5 ms.
    fn align_back(&mut self, old: u64, back: f64, serves: u64) -> (f64, f64) {
        let len = (serves as usize).min(self.splice_frames);
        let room = (self.most_back - back).max(0.0) as usize;
        let search = self.splice_frames.min(room);
        if len < 2 || search == 0 {
            return (back, 0.0);
        }
        let a = frame_of(old);
        // The old head's frames over the crossfade, into the history.
        self.take_until(
            a.wrapping_add(len as u32)
                .wrapping_add(self.converter.spec().half() as u32 + 1),
        );
        let len = len.min(frames_between(self.converter.written(), a).max(0) as usize);
        let base = back as u32;
        let best = self.best_lag(a, a.wrapping_sub(base), search, len);
        (back + best.0 as f64, best.1)
    }

    /// A skip's jump, aligned the same way: from `ahead` frames to up to
    /// 5 ms shorter (never below 0). Returns the jump and its correlation.
    pub(super) fn align_ahead(&mut self, old: u64, ahead: f64, serves: u64) -> (f64, f64) {
        let len = (serves as usize).min(self.splice_frames);
        let search = self.splice_frames.min(ahead as usize);
        if len < 2 || search == 0 {
            return (ahead, 0.0);
        }
        let a = frame_of(old);
        let jump = ahead as u32;
        self.take_until(
            a.wrapping_add(jump)
                .wrapping_add(len as u32)
                .wrapping_add(self.converter.spec().half() as u32 + 1),
        );
        let len =
            len.min(frames_between(self.converter.written(), a.wrapping_add(jump)).max(0) as usize);
        let best = self.best_lag(a, a.wrapping_add(jump), search, len);
        (ahead - best.0 as f64, best.1)
    }

    /// Of the candidates `top − d` for `d` in `0..=search`, the one whose
    /// `len` frames best match (normalised correlation) the `len` frames
    /// from `a`, on a mix of at most [`ALIGN_CHANNELS`] channels, coarse
    /// then fine ([`ALIGN_COARSE_BUDGET`]): `(d, correlation)`. Bounded by
    /// [`align_multiply_adds`](AdapterOutput::align_multiply_adds), whatever
    /// the channels and the rate.
    fn best_lag(&mut self, a: u32, top: u32, search: usize, len: usize) -> (usize, f64) {
        let len = len.min(self.align_a.len());
        let search = search.min(self.align_b.len().saturating_sub(len + 1));
        if len == 0 {
            return (0, 0.0);
        }
        let (Some(x), Some(y)) = (
            self.align_a.get_mut(..len),
            self.align_b.get_mut(..search + len),
        ) else {
            return (0, 0.0);
        };
        self.converter.mix_into(a, ALIGN_CHANNELS, x);
        self.converter
            .mix_into(top.wrapping_sub(search as u32), ALIGN_CHANNELS, y);
        let (x, y) = (&*x, &*y);
        // Candidate d is y from search − d.
        let score = |d: usize, stride: usize| {
            y.get(search - d..search - d + len)
                .map_or(0.0, |y| normalised(x, y, stride))
        };
        let s = coarse_step(len, search);
        let mut best = (0usize, f64::MIN);
        for d in (0..=search).step_by(s) {
            let c = score(d, s);
            if c > best.1 {
                best = (d, c);
            }
        }
        let (lo, hi) = (best.0.saturating_sub(s - 1), (best.0 + s - 1).min(search));
        let mut fine = (best.0, f64::MIN);
        for d in lo..=hi {
            let c = score(d, 1);
            if c > fine.1 {
                fine = (d, c);
            }
        }
        fine
    }

    /// Whether the producer has missed [`STOP_PERIODS`] source periods
    /// (plus J) since its last push, by the host times: it stopped, so a
    /// pull short of frames fades out rather than repeating.
    pub(super) fn producer_overdue(&self, time_ns: Option<u64>) -> bool {
        let (Some(now), Some(mark)) = (time_ns, self.last_mark) else {
            return false;
        };
        let Some(then) = mark.time_ns else {
            return false;
        };
        let since = (i128::from(now) - i128::from(then)) as f64 * 1e-9;
        let period = self.inner.source_period as f64 / f64::from(self.inner.source_rate);
        since > STOP_PERIODS * period + self.jitter
    }

    /// Widens J by a step (up to 3 ms) after a slip; F* follows.
    pub(super) fn widen(&mut self) {
        let wider = (self.jitter + JITTER_STEP_SECONDS).min(MAX_JITTER_SECONDS);
        if wider > self.jitter {
            self.jitter = wider;
            let target = self.inner.target_for(wider);
            self.drift.shift(self.target - target);
            self.target = target;
        }
    }

    /// A jump back into the history by `back` frames (aligned), with a
    /// crossfade from the old head. Returns the jump.
    pub(super) fn jump_back(&mut self, back: f64, serves: u64) -> f64 {
        let old = self.position;
        let (back, score) = self.align_back(old, back, serves);
        self.position = self.position.wrapping_sub((back as u64) << 32);
        self.crossfade = Some(self.crossfade_from(old, score >= MATCHED));
        back
    }
}
