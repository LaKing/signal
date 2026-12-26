// The selected instance’s meters, from scope and parameters streams.
// A part of <signal-schematic>’s class (ui/controls/schematic.js `withParts`): `this` is the schematic.

import { candidates, LEVEL_RATE, levelPlan, levelSpan, parameterSpan, SLOTS } from '../../lib/schematic-levels.js';

/** A meter with nothing to show. */
const NO_SPAN = Object.freeze({ lo: 0, hi: 0, text: null });

/** The parameters one schematic stream follows at most (the host's per-callback observation limit). */
const PARAMETER_STREAM_MAX = 64;

/** A scope block as the sidebar says it: its peak in dBFS without a range, else its lowest and highest value. */
function scopeText(points, range) {
  let lo = Infinity;
  let hi = -Infinity;
  let peak = 0;
  for (const v of points ?? []) {
    if (!Number.isFinite(v)) continue;
    lo = Math.min(lo, v);
    hi = Math.max(hi, v);
    peak = Math.max(peak, Math.abs(v));
  }
  if (!range) return peak > 0 ? `${(20 * Math.log10(peak)).toFixed(1)} dB` : '−∞ dB';
  return lo > hi ? '—' : lo === hi ? valueText(lo) : `${valueText(lo)} … ${valueText(hi)}`;
}

/** A value, 4 significant digits. */
function valueText(v) {
  return Number.isFinite(v) ? String(Number(v.toPrecision(4))) : '—';
}

export class LevelsPart {
  // Level bars.

  updateLevels() {
    clearTimeout(this.retryTimer);
    this.retryTimer = null;
    if (!this.connection) return;
    const all = this.drawn && this.graph ? candidates(this.drawn, this.graph, this.metered, this.viewport) : [];
    const wanted = all.filter((c) => c.source === 'scope');
    for (const c of wanted) this.levelRanges.set(c.port, c.range);
    this.updateParameters(all.filter((c) => c.source === 'parameter'));
    const plan = levelPlan({
      wanted,
      granted: new Set(this.levelSubs.keys()),
      refused: this.refused,
      active: this.active,
      now: performance.now(),
      slots: this.connection.description?.scopes?.slots ?? SLOTS,
      scopes: this.scopes,
    });
    for (const port of plan.unsubscribe) this.dropLevel(port);
    for (const port of plan.subscribe) this.takeLevel(port);
    this.states = new Map(wanted.map((c) => [c.address, { state: plan.states.get(c.address), port: c.port }]));
    for (const c of all) {
      if (c.source !== 'parameter') continue;
      const live = this.active && this.paramStream?.subscribed;
      this.states.set(c.address, { state: live ? 'live' : this.active ? 'pending' : 'idle', port: `param ${c.port}` });
    }
    this.applyBars();
    // Only while a request could succeed; otherwise the next `scopes` says.
    if (this.active && plan.retry !== null) this.retryTimer = setTimeout(() => this.updateLevels(), plan.retry);
  }

  takeLevel(port) {
    this.refused.delete(port);
    const stop = this.connection.subscribe(
      { stream: 'scope', port, rate: LEVEL_RATE },
      (frame) => {
        const range = this.levelRanges.get(port) ?? null;
        this.levels.set(port, { ...levelSpan(frame.values, range), text: scopeText(frame.values, range) });
        this.scheduleBars();
      },
      {
        onSubscribed: () => this.markLive(port),
        onError: (error) => {
          this.dropLevel(port);
          this.refused.set(port, performance.now());
          if (error.code === 'no-scope-slot' || error.code === 'busy') this.updateLevels();
        },
      },
    );
    this.levelSubs.set(port, stop);
  }

  markLive(port) {
    for (const entry of this.states?.values() ?? []) if (entry.port === port) entry.state = 'live';
    this.applyBars();
  }

  dropLevel(port) {
    this.levelSubs.get(port)?.();
    this.levelSubs.delete(port);
    this.levels.delete(port);
  }

  /**
   * The selected instance's parameters, as one `parameters` stream (no
   * scope slot): its effective values, each scaled to its range. A new
   * set of addresses starts it again; none, or inactive, stops it.
   */
  updateParameters(wanted) {
    const addresses = this.active ? [...new Set(wanted.map((c) => c.port))].slice(0, PARAMETER_STREAM_MAX) : [];
    const key = addresses.join('\t');
    if (this.paramStream?.key === key) return;
    this.paramStream?.stop?.();
    for (const port of this.paramStream?.addresses ?? []) this.levels.delete(`param ${port}`);
    this.paramStream = null;
    if (!addresses.length || !this.connection) return;
    const ranges = new Map(wanted.map((c) => [c.port, c.range]));
    const stream = { key, addresses, subscribed: false, stop: null };
    stream.stop = this.connection.subscribe(
      { stream: 'parameters', addresses, rate: 30 },
      (frame) => {
        for (const [i, port] of addresses.entries()) {
          const v = frame?.values?.[i];
          if (!v) continue;
          this.levels.set(`param ${port}`, { ...parameterSpan(v.effective, ranges.get(port) ?? null), text: valueText(v.effective) });
        }
        this.scheduleBars();
      },
      {
        onSubscribed: () => {
          stream.subscribed = true;
          for (const entry of this.states?.values() ?? []) if (entry.port.startsWith('param ')) entry.state = 'live';
          this.applyBars();
        },
        onError: () => {
          if (this.paramStream === stream) this.paramStream = null;
        },
      },
    );
    this.paramStream = stream;
  }

  releaseLevels() {
    clearTimeout(this.retryTimer);
    clearTimeout(this.levelTimer);
    for (const port of [...this.levelSubs.keys()]) this.dropLevel(port);
    this.paramStream?.stop?.();
    this.paramStream = null;
  }

  scheduleBars() {
    if (this.barsPending || !this.active) return;
    this.barsPending = true;
    requestAnimationFrame(() => {
      this.barsPending = false;
      this.applyBars();
    });
  }

  applyBars() {
    for (const [address, shown] of this.bars) {
      const entry = this.states?.get(address);
      const state = entry?.state ?? 'idle';
      const span = state === 'live' ? this.levels.get(entry.port) ?? NO_SPAN : NO_SPAN;
      const level = `${span.lo} ${span.hi}`;
      // Written only when changed: a pan frame touches no bar. A span at one value is a 1 px tick.
      if (shown.state !== state) shown.bar.setAttribute('data-state', state);
      if (shown.level !== level) {
        const width = Math.max(span.hi > span.lo || span.hi > 0 ? 1 : 0, shown.width * (span.hi - span.lo));
        shown.fill.setAttribute('x', String(shown.x + shown.width * span.lo));
        shown.fill.setAttribute('width', String(width));
      }
      shown.state = state;
      shown.level = level;
    }
    // A selected pin's level in the sidebar: its bar's, while one shows.
    const meter = this.sideMeter;
    if (meter) {
      const entry = this.states?.get(meter.address);
      const state = entry ? entry.state ?? 'idle' : 'off';
      const span = state === 'live' ? this.levels.get(entry.port) ?? NO_SPAN : NO_SPAN;
      const text = { live: span.text ?? '…', idle: 'stopped', pending: '…', 'no-slot': 'no slot', off: 'not on screen' }[state] ?? state;
      const key = `${state} ${span.lo} ${span.hi} ${text}`;
      if (meter.shown !== key) {
        meter.fill.style.transformOrigin = 'left';
        meter.fill.style.transform = `translateX(${100 * span.lo}%) scaleX(${span.hi - span.lo})`;
        meter.state.textContent = text;
        meter.shown = key;
      }
    }
  }
}
