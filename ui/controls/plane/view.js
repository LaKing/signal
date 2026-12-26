// The plane’s view: its measures and bands, drawing under a transform, and travelling between levels.
// A part of <signal-plane>’s class (ui/controls/plane.js `withParts`): `this` is the plane.

import { CONTROL_BAND, depthOf, ENGINE_BAND, engineBand, fitAll, fitScale, fitWidth, instrumentAt, levelOf, LIFT, MARGIN_PX, planeFades, splitDepth, toPlane, WIRING_BAND, zoomAbout } from '../../lib/plane-zoom.js';
import { ease, HIT_OPACITY, tween, ZOOM_MS } from '../../lib/board-zoom.js';
import { CABLES_SURROUND, clampTop, hide, opacity, plain } from './shared.js';

export class ViewPart {
  // The view.

  measure() {
    const r = this.stage?.getBoundingClientRect?.();
    if (!r) return;
    const w = Math.round(r.width);
    const h = Math.round(r.height);
    if (w === this.viewport.w && h === this.viewport.h) return;
    const was = this.viewport;
    this.viewport = { w, h };
    if (!(w > 0)) return;
    // Shown again (a tab): the panels are measured now.
    if (!was.w) this.relayoutSoon();
    if (!this.layout) return;
    if (!this.fitted || !this.touched) {
      this.fitted = true;
      this.view = fitAll(this.layout.bounds, this.viewport);
    } else if (Math.abs(this.scaleRatio() - 1) < 1e-6 || this.level() === 'stack') {
      const rect = this.focusRect();
      if (rect) this.view = fitWidth(rect, this.viewport, this.view);
    }
    this.render();
  }

  /** At the Setup level the focus follows the pointer: the Stack under screen point `at`, else the nearest. */
  focusUnder(at) {
    if (!this.layout?.stacks.size) return;
    const p = toPlane(this.view, at);
    let best = null;
    for (const [name, r] of this.layout.stacks) {
      const dx = Math.max(r.x - p.x, 0, p.x - (r.x + r.w));
      const dy = Math.max(r.y - p.y, 0, p.y - (r.y + r.h));
      const d = Math.hypot(dx, dy);
      if (!best || d < best.d) best = { name, d };
    }
    if (best && best.name !== this.focused) {
      this.focused = best.name;
      this.barKey = null;
    }
  }

  /** The focused Stack's rectangle (plane units), or null. */
  focusRect() {
    return (this.focused && this.layout?.stacks.get(this.focused)) || null;
  }

  /** The focused Stack's instrument rectangles on the plane (plane units), for the instrument that opens. */
  instrumentRects() {
    const rect = this.focusRect();
    const s = this.stacks.get(this.focused);
    if (!rect || !s?.layout) return [];
    return s.layout.rects.map((r) => ({ entry: r.entry, x: rect.x + r.x, y: rect.y + r.y, w: r.w, h: r.h }));
  }

  /** The focused Stack's fit scale (the zoom's reference), or the whole plane's. */
  fitK() {
    const rect = this.focusRect();
    return rect && this.viewport.w ? fitScale(rect, this.viewport) : null;
  }

  /** The view's depth (`depthOf`): its scale over the focused Stack's fit, plus the lift at the fit. Every level and fade is a function of it. */
  ratio(view = this.view, lift = this.lift) {
    const fit = this.fitK();
    return fit ? depthOf(view.k / fit, lift) : 0;
  }

  /** The view's scale over the focused Stack's fit alone. */
  scaleRatio(view = this.view) {
    const fit = this.fitK();
    return fit ? view.k / fit : 0;
  }

  /** The opened instrument's engine band (`engineBand`, from its cube as laid out; the default until it is). */
  engineBandNow() {
    // Below the control band the default band does: no Control plane is laid out before it first shows.
    // A chosen layer draws each drawing wholly in or out: no cube decides a band there.
    if (this.layer || this.ratio() < CONTROL_BAND[0]) return ENGINE_BAND;
    const cube = this.controlNow()?.layout?.cube;
    const fit = this.fitK();
    if (!cube || !fit || !this.viewport.w) return ENGINE_BAND;
    const cubeFit = Math.min((this.viewport.w - 2 * MARGIN_PX) / cube.w, (this.viewport.h - 2 * MARGIN_PX) / cube.h);
    return engineBand(depthOf(cubeFit / fit, LIFT));
  }

  level(view = this.view) {
    if (this.layer) return this.layer;
    return levelOf(this.ratio(view), this.engineBandNow());
  }

  /** The depth the fades are drawn at: the zoom's, or the chosen layer's own (each drawing wholly in or out). */
  fadeDepth() {
    if (!this.layer) return this.ratio();
    if (this.layer === 'setup') return 0;
    if (this.layer === 'stack') return 1;
    if (this.layer === 'wiring') return WIRING_BAND[1];
    if (this.layer === 'control') return CONTROL_BAND[1];
    return this.engineBandNow()[1];
  }

  /**
   * The opacities drawn now (`planeFades` at `fadeDepth`). At the Engine
   * layer chosen alone only the Engine drawing shows in the focused Stack:
   * the front panels, the Wiring and the Control drawings are out.
   */
  fadesNow() {
    const fades = planeFades(this.fadeDepth(), this.engineBandNow());
    return this.layer === 'engine' ? { ...fades, panels: 0, controls: 0, board: 0, openWiring: 0, sheet: 0, deep: 1 } : fades;
  }

  /** The person (or a command) moved the view: from now on it is theirs, never fitted again by itself. */
  setView(view) {
    this.stopTravel();
    this.touched = true;
    this.view = view;
    this.render();
  }

  /**
   * Dev-only, for measuring (ADR 0051 test 9: at most 5 000 drawn elements; docs/benchmarks.md):
   * what the plane holds and draws now. `elements`: every element under it, the front panels'
   * and controls' shadow roots included; `drawn`: those shown (not `display: none`, `[hidden]` or
   * `visibility: hidden`, under no zero opacity); both per layer (`setup`, each Stack by name,
   * `chrome` the bar and notes; the Engine drawing is its Stack's). `renders` and `renderMs`: the
   * view's renders since the plane was made, and their script time. Reads computed styles,
   * so it is called by a measurement, never per frame. Never writes anything. An order of
   * magnitude, not an exact count: light-DOM children of a shadow host count whether slotted
   * or not, and overlays on the stage (the chooser, Edit layout) are in no layer.
   */
  metrics() {
    const walk = (node, shown, out) => {
      for (const child of node.children ?? []) {
        let on = shown;
        if (on) {
          const style = getComputedStyle(child);
          on = style.display !== 'none' && !child.hidden && Number(style.opacity) > 0;
          if (on && style.visibility === 'hidden') {
            out.elements++;
            if (child.shadowRoot) walk(child.shadowRoot, on, out);
            walk(child, on, out);
            continue;
          }
        }
        out.elements++;
        if (on) out.drawn++;
        if (child.shadowRoot) walk(child.shadowRoot, on, out);
        walk(child, on, out);
      }
      return out;
    };
    const layer = (element) => {
      if (!element) return { elements: 0, drawn: 0 };
      const style = getComputedStyle(element);
      const on = style.display !== 'none' && !element.hidden && Number(style.opacity) > 0 && style.visibility !== 'hidden';
      return walk(element, on, { elements: 1, drawn: on ? 1 : 0 });
    };
    const setup = [layer(this.cableSvg), layer(this.setupSvg)];
    const layers = { setup: { elements: setup[0].elements + setup[1].elements, drawn: setup[0].drawn + setup[1].drawn }, chrome: { elements: 0, drawn: 0 } };
    for (const part of [this.bar, this.notes]) {
      const counted = layer(part);
      layers.chrome.elements += counted.elements;
      layers.chrome.drawn += counted.drawn;
    }
    const stacks = {};
    for (const [name, s] of this.stacks) stacks[name] = layer(s.element);
    const all = [layers.setup, layers.chrome, ...Object.values(stacks)];
    return {
      level: this.level(),
      view: { ...this.view },
      focused: this.focused,
      opened: this.opened,
      elements: all.reduce((n, c) => n + c.elements, 0),
      drawn: all.reduce((n, c) => n + c.drawn, 0),
      layers: { ...layers, stacks },
      renders: this.renders ?? 0,
      renderMs: Math.round((this.renderMs ?? 0) * 1000) / 1000,
    };
  }

  /** The view drawn: one transform, the fades of its ratio; each level's drawing laid out once, when it first shows. */
  render() {
    const t0 = performance.now();
    this.drawView();
    this.renders = (this.renders ?? 0) + 1;
    this.renderMs = (this.renderMs ?? 0) + performance.now() - t0;
  }

  /** The zoom came to rest: canvases draw again at the scale now seen. */
  settleLater() {
    // No compositor layer, not even while zooming (the owner's, 2026-11-02): every frame is drawn at the scale it is
    // seen at, vectors and text sharp. Canvases (the piano roll) draw again once the zoom rests (`signal-rescale`).
    clearTimeout(this.settleTimer);
    this.settleTimer = setTimeout(() => {
      if (typeof Event === 'function') document.dispatchEvent?.(new Event('signal-rescale'));
    }, 150);
  }

  drawView() {
    if (!this.world || !this.viewport.w) return;
    const v = this.view;
    const transform = `translate(${v.x}px, ${v.y}px) scale(${v.k})`;
    if (this.world.style.transform !== transform) {
      this.world.style.transform = transform;
      // A layer only while the scale changes: a pan alone moves the drawing as drawn, sharp.
      if (v.k !== this.drawnK) this.settleLater();
      this.drawnK = v.k;
    }
    this.renderText(v.k);
    const r = this.fadeDepth();
    const fades = this.fadesNow();
    const level = this.layer ?? levelOf(r, this.engineBandNow());
    this.dataset.level = level;
    // The cables fade less than the rest of the Setup: deeper in, they still show through the Wiring level's Stack.
    opacity(this.cableSvg, Math.max(fades.setup, CABLES_SURROUND));
    opacity(this.setupSvg, fades.setup);
    for (const [name, s] of this.stacks) {
      const focused = name === this.focused;
      opacity(s.element, focused ? 1 : fades.setup);
      // The focused Stack's front panels, card by card: the opened instrument's live controls come back at Control (x-ray).
      for (const [entry, card] of s.cards) {
        // At Control every instrument's live controls show over its sheet; deeper, the opened one's.
        const opened = focused && (entry === this.opened || fades.sheet > 0);
        const o = !focused ? 1 : opened ? fades.controls : fades.panels;
        opacity(card, o);
        const hidden = o < 0.002 ? 'hidden' : '';
        if (card.style.visibility !== hidden) {
          card.style.visibility = hidden;
          card.toggleAttribute('data-faded', Boolean(hidden));
        }
        // Faded to the surround (the Engine under it), it takes no press: a click goes to the wire under it.
        const inert = o < HIT_OPACITY;
        if (card.inert !== inert) {
          card.inert = inert;
          card.style.pointerEvents = inert ? 'none' : '';
        }
        const xray = opened && fades.control > 0;
        if (card.hasAttribute('data-xray') !== xray) card.toggleAttribute('data-xray', xray);
      }
      if (!focused) {
        hide(s.wiringSvg);
        hide(s.controlSvg);
        hide(s.engineSvg);
      }
    }
    this.renderWiring(fades);
    this.renderControl(fades);
    this.renderEngine(fades);
    this.renderBar(level, this.layer ? this.scaleRatio() : r, level === 'engine' ? this.chipsNow() : []);
  }

  // Travel: a focus, Fit, Escape and Enter animate the view (ADR 0047 §8's curve), at once with reduced motion.

  travel(to, lift = this.lift) {
    this.stopTravel();
    this.touched = true;
    const from = this.view;
    const fromLift = this.lift;
    const reduced = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    if (reduced) {
      this.view = to;
      this.lift = lift;
      this.render();
      return;
    }
    const start = performance.now();
    this.travelTarget = to;
    this.travelLift = lift;
    const step = (now) => {
      const t = Math.min(1, (now - start) / ZOOM_MS);
      this.lift = t >= 1 ? lift : fromLift + (lift - fromLift) * ease(t);
      this.view = t >= 1 ? to : plain(tween(from, to, ease(t)));
      this.render();
      this.traveling = t < 1 ? requestAnimationFrame(step) : null;
    };
    this.traveling = requestAnimationFrame(step);
  }

  stopTravel() {
    if (this.traveling) cancelAnimationFrame(this.traveling);
    this.traveling = null;
  }

  /** A travel under way ends where it was going (a scroll during a focus scrolls the fitted Stack, never one half-way there). */
  settleTravel() {
    if (!this.traveling) return;
    this.stopTravel();
    this.view = this.travelTarget;
    this.lift = this.travelLift ?? this.lift;
  }

  /**
   * A screen icon's click (the owner's, 2026-11-02): the Stack, or one of its
   * instruments, glides onto the screen whole (the view's travel; the layer
   * is kept). The Stack becomes the focused one; an instrument the opened one.
   */
  fitOnScreen(name, entry) {
    const rect = this.layout?.stacks.get(name);
    if (!rect) return;
    if (this.focused !== name) {
      this.focused = name;
      this.barKey = null;
    }
    let target = rect;
    if (entry) {
      const r = this.stacks.get(name)?.layout?.rects.find((x) => x.entry === entry);
      if (!r) return;
      target = { x: rect.x + r.x, y: rect.y + r.y, w: r.w, h: r.h };
      this.opened = entry;
      this.barKey = null;
    }
    this.touched = true;
    this.travel(fitAll(target, this.viewport), 0);
  }

  /** The whole plane in view: the Setup level. */
  fitSetup() {
    if (this.layer && this.layer !== 'setup') this.chooseLayer('setup');
    if (this.layout) this.travel(fitAll(this.layout.bounds, this.viewport), 0);
  }

  /** The view zoomed about `at` (the stage's centre) to depth `z` (`depthOf`); the selection is untouched. */
  travelTo(z, at = { x: this.viewport.w / 2, y: this.viewport.h / 2 }) {
    const fit = this.fitK();
    if (!fit) return;
    const { r, lift } = splitDepth(z);
    let to = zoomAbout(this.view, (fit * r) / this.view.k, at, fit, this.engineBandNow()[1]);
    to = { ...to, ...clampTop(to, this.focusRect(), this.viewport) };
    this.travel(to, lift);
  }

  /** Wiring → Control: the instrument at the stage's centre opens, the view zoomed about its centre to the control band's end. */
  openAtCentre() {
    const centre = { x: this.viewport.w / 2, y: this.viewport.h / 2 };
    const entry = instrumentAt(this.instrumentRects(), toPlane(this.view, centre));
    if (entry) this.opened = entry;
    this.barKey = null;
    this.travelTo(CONTROL_BAND[1], centre);
  }
}
