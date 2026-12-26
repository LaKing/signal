// The plane’s Control level (ADR 0051 §8): each instrument’s controls, their legs into the engine and the automation drawn over its front panel.
// A part of <signal-plane>’s class (ui/controls/plane.js `withParts`): `this` is the plane.

import { PU } from '../../lib/plate.js';
import { NOT_CONTROLS, READERS, bindList } from '../../lib/schematic-controls.js';
import { polylinePath } from '../../lib/plane-wiring.js';
import { controlLayout } from '../../lib/plane-control.js';
import { formatValue } from '../../lib/format.js';
import { toPosition } from '../../lib/taper.js';
import { ARROW_COLOURS, CORNERS, hide, opacity, show, svg } from './shared.js';

export class ControlPart {
  // The Control level: the opened instrument's control plane (ui/lib/plane-control.js), laid out when it first opens.

  /** The opened instrument's Control plane, or null. */
  controlNow() {
    return this.controlFor(this.opened);
  }

  /** Every instrument's Control plane in the focused Stack (the owner's, 2026-11-02: Control shows them all), drawn again when one changed. */
  controlsNow() {
    const s = this.stacks.get(this.focused);
    if (!s?.layout) return [];
    const all = s.layout.rects.map((r) => this.controlFor(r.entry)).filter(Boolean);
    const key = all.map((c) => c.key).join('\n\n');
    if (s.controlDrawn !== key) {
      s.controlDrawn = key;
      this.drawControls(s, all);
    }
    return all;
  }

  /** Instrument `entry`'s Control plane, or null (laid out once per graph, panel, Stack layout and instrument). */
  controlFor(entry) {
    const s = this.stacks.get(this.focused);
    const r = s?.layout?.rects.find((x) => x.entry === entry);
    if (!entry || !r || !s.cards.get(entry)) return null;
    const packages = this.packagesNow();
    const pkg = packages?.map.get(entry);
    const front = packages?.fronts.get(entry);
    if (!pkg || !front?.measured) return null;
    s.controls ??= new Map();
    const known = s.controls.get(entry);
    const key = `${packages.key}\n${entry}`;
    if (known?.key === key) return known;
    const t0 = performance.now();
    const wiring = this.wiringNow();
    // A cable from outside enters level with the Wiring level's port of the same connection (its package's pin).
    const edgeYs = new Map((wiring?.layout.ports ?? []).filter((p) => p.entry === entry && p.side === 'in').map((p) => [p.address, p.y]));
    // The package is the one the Wiring and the Engine draw: the same place, the same pins.
    const layout = controlLayout({ rect: { x: r.x, y: r.y, w: r.w, h: r.h }, controls: front.controls, blocked: front.blocked, engine: pkg.names, autos: front.autos, edgeYs, inner: front.inner, title: pkg.title, pkg });
    const control = { key, entry, layout, controls: front.controls, autos: front.autos, ms: performance.now() - t0 };
    s.controls.set(entry, control);
    return control;
  }

  /**
   * The opened card's controls measured on the plane (plane units,
   * Stack-relative), from its live elements: `{controls, blocked}`, or null
   * while it is not laid out. A function of the panel's layout, never of
   * the zoom (the screen rectangles are divided by the card's own scale).
   */
  measureControls(card, r) {
    const cr = card.getBoundingClientRect();
    const k = cr.width / Math.max(1e-9, r.panel.w);
    if (!(k > 0) || !(cr.width > 0)) return null;
    const at = (e) => {
      const er = e.getBoundingClientRect();
      return { x: r.panel.x + (er.left - cr.left) / k, y: r.panel.y + (er.top - cr.top) / k, w: er.width / k, h: er.height / k };
    };
    const controls = [];
    for (const e of card.querySelectorAll('[bind]')) {
      const type = e.localName.replace(/^signal-/, '');
      if (!e.localName.startsWith('signal-') || NOT_CONTROLS.has(type)) continue;
      const binds = bindList(e.getAttribute('bind'));
      if (!binds.length) continue;
      controls.push({ id: `control ${controls.length}`, element: e, tag: e.localName, type, binds, writes: !READERS.has(type), label: e.getAttribute('label') ?? '', rect: at(e) });
    }
    // A heading blocks its text, not the whole width its block takes (the engine package may stand beside it), and room
    // after it for the Wiring's and the Engine's instrument titles, drawn there a little further right.
    const heading = (h) => {
      const range = document.createRange?.();
      range?.selectNodeContents(h);
      const tr = range?.getBoundingClientRect?.();
      if (!(tr?.width > 0)) return at(h);
      const box = at(h);
      return { x: box.x, y: box.y, w: Math.min(box.w, (tr.right - cr.left) / k + r.panel.x - box.x + 8 * PU), h: box.h };
    };
    const blocked = [...card.querySelectorAll(':scope > h1, :scope > h2')].map(heading);
    return { controls, blocked };
  }

  /** The Stack's Control drawing: each instrument's plane, its items' ids led by its entry. */
  drawControls(s, controls) {
    const root = svg('g', { transform: 'translate(-2 -2)' });
    s.controlItems = [];
    s.controlElements = new Map();
    s.readouts = new Map();
    s.netMarks = { ...s.netMarks, control: [] };
    for (const control of controls) {
      const one = this.drawControl(control);
      s.netMarks.control.push(...one.marks);
      root.append(one.root);
      for (const item of one.items) s.controlItems.push({ ...item, id: `${control.entry}|${item.id}`, entry: control.entry });
      for (const [id, element] of one.elements) s.controlElements.set(`${control.entry}|${id}`, element);
      for (const [id, ro] of one.readouts) s.readouts.set(`${control.entry}|${id}`, ro);
    }
    // An arrowhead per kind, its colour written out: WebKit draws a marker's \`context-stroke\` black.
    const defs = svg('defs');
    for (const [kind, colour] of Object.entries(ARROW_COLOURS)) {
      const marker = svg('marker', { id: `plane-arrow-${kind}`, viewBox: '0 0 8 8', refX: 7, refY: 4, markerWidth: 6, markerHeight: 6, orient: 'auto-start-reverse' });
      marker.append(svg('path', { d: 'M0 0 L8 4 L0 8 z', fill: colour }));
      defs.append(marker);
    }
    s.controlSvg.replaceChildren(defs, root);
    s.controlShown = null;
    this.markSelection();
  }

  /** One instrument's Control plane drawn: its group, hit items, elements by id and readouts. */
  drawControl(control) {
    const { layout } = control;
    const root = svg('g');
    const r = layout.rect;
    const elements = new Map();
    const items = [];
    root.append(svg('rect', { class: 'c-sheet', x: r.x, y: r.y, width: r.w, height: r.h, rx: 4 }));
    // Each bound control's footprint on the sheet (the owner's, 2026-11-02): what its leg leaves from, as the grabbed outline.
    const legged = new Set(layout.legs.map((l) => l.control));
    for (const c of control.controls) {
      if (!legged.has(c.id) || !c.rect) continue;
      root.append(svg('rect', { class: 'c-footprint', x: c.rect.x - 3, y: c.rect.y - 3, width: c.rect.w + 6, height: c.rect.h + 6, rx: 7 }));
    }
    // The legs run bare in their band, no ribbon box over them (the owner's, 2026-11-04).
    for (const l of layout.legs) {
      const path = svg('path', { class: `c-leg${l.reads ? ' reads' : ''}`, d: polylinePath(l.points, 3, CORNERS) });
      path.append(svg('title', {}, `${control.controls.find((c) => c.id === l.control)?.label || l.address} ⇢ ${l.address}`));
      root.append(path);
      elements.set(l.id, path);
      items.push({ kind: 'leg', id: l.id, leg: l, points: l.points });
      const via = svg('circle', { class: 'c-via', cx: l.via.x, cy: l.via.y, r: 2.5 });
      root.append(via);
      const viaId = `via ${l.control}`;
      elements.set(viaId, via);
      items.push({ kind: 'via', id: viaId, control: l.control, x: l.via.x, y: l.via.y });
    }
    for (const w of layout.wires) {
      const path = svg('path', { class: `c-auto k-${w.auto.kind}${w.auto.inner ? ' inner' : ''}${w.auto.source === 'external' ? ' external' : ''}`, d: polylinePath(w.points, 4, CORNERS), 'marker-end': `url(#plane-arrow-${w.auto.kind})` });
      path.append(svg('title', {}, `${w.auto.source === 'external' ? 'External control cable' : 'Automation'}: ${w.auto.from} → ${w.auto.to}${w.auto.inner ? ` (inside ${w.auto.level}: edited in its Engine)` : ''}`));
      root.append(path);
      elements.set(w.id, path);
      items.push({ kind: 'auto', id: w.id, auto: w.auto, points: w.points });
    }
    // The engine package: the one the Wiring and the Engine draw, at the same place with the same signal pins.
    const c = layout.cube;
    const package_ = this.drawPackage(c, 'control', `${c.title}’s engine: ${c.names.join(', ') || 'no instances'}. Its inside is the Engine layer’s.`);
    const cube = package_.g;
    root.append(cube);
    elements.set('cube', cube);
    items.push({ kind: 'cube', id: 'cube', x: c.x, y: c.y, w: c.w, h: c.h });
    for (const p of layout.pins) {
      const dot = svg('circle', { class: 'c-pin', cx: p.x, cy: p.y, r: 3.5 });
      dot.append(svg('title', {}, p.address));
      root.append(dot);
      elements.set(p.id, dot);
      items.push({ kind: 'param', id: p.id, address: p.address, x: p.x, y: p.y });
    }
    for (const p of layout.autoPins) {
      const dot = svg('circle', { class: 'c-auto-pin', cx: p.x, cy: p.y, r: 4 });
      root.append(dot, svg('text', { class: 'c-auto-label', x: p.x - 8, y: p.y + 4, 'text-anchor': 'end' }, String(p.address).replace(/^\/[^/]+\//, '')));
      elements.set(p.id, dot);
      items.push({ kind: 'auto-pin', id: p.id, pin: p, x: p.x, y: p.y });
    }
    for (const p of [...layout.externalPins, ...layout.edgePins]) {
      const dot = svg('circle', { class: `c-edge ${p.kind}`, cx: p.x, cy: p.y, r: 5 });
      dot.append(svg('title', {}, p.kind === 'external' ? `${p.from} → ${p.address}: an external control cable through the instrument’s edge` : `${p.address}: bound outside the instrument`));
      root.append(dot);
      elements.set(p.id, dot);
      items.push({ kind: p.kind, id: p.id, pin: p, x: p.x, y: p.y });
    }
    // The inner value's readouts (ADR 0050 §11): text and a bar on the control's range, updated from the `parameters` stream.
    const readouts = new Map();
    for (const ro of layout.readouts) {
      const g = svg('g', { class: 'c-readout' });
      const text = svg('text', { class: 'c-readout-text', x: ro.x + ro.w / 2, y: ro.y + 9, 'text-anchor': 'middle' }, 'inner —');
      const track = svg('rect', { class: 'c-readout-track', x: ro.x + 4, y: ro.y + 11, width: ro.w - 8, height: 2.5 });
      const fill = svg('rect', { class: 'c-readout-fill', x: ro.x + 4, y: ro.y + 11, width: 0, height: 2.5 });
      g.append(text, track, fill);
      g.append(svg('title', {}, `The inner value at ${ro.address}: what the engine plays, its own modulation included`));
      root.append(g);
      const element = control.controls.find((x) => x.id === ro.control)?.element ?? null;
      readouts.set(ro.id, { ...ro, text, fill, element, shown: '' });
    }
    return { root, items, elements, readouts, marks: package_.marks };
  }

  renderControl(fades) {
    const s = this.stacks.get(this.focused);
    if (!s) return;
    const controls = fades.sheet > 0 ? this.controlsNow() : [];
    if (!controls.length) {
      hide(s.controlSvg);
      this.updateInner([]);
      return;
    }
    show(s.controlSvg);
    opacity(s.controlSvg, fades.sheet);
    this.cull(s, s.controlItems, s.controlElements, 'controlShown');
    this.updateInner(controls.flatMap((c) => c.layout.readouts));
  }

  /** The inner values' stream (`parameters`, ADR 0050 §11): subscribed while a Control plane shows them, at most 64. */
  updateInner(readouts) {
    const addresses = [...new Set(readouts.map((r) => r.address))].slice(0, 64);
    const key = addresses.join('\t');
    // The same addresses: readouts drawn anew show the values already in (frames come only on change).
    if (this.innerStream?.key === key) return this.scheduleInner();
    this.innerStream?.stop?.();
    this.innerStream = null;
    if (!addresses.length || !this.connection?.subscribe) return;
    const stream = { key, addresses, values: new Map(), stop: null };
    stream.stop = this.connection.subscribe({ stream: 'parameters', addresses, rate: 30 }, (frame) => {
      addresses.forEach((a, i) => {
        const v = frame?.values?.[i];
        if (v) stream.values.set(a, v.effective);
      });
      this.scheduleInner();
    });
    this.innerStream = stream;
  }

  scheduleInner() {
    if (this.innerPending) return;
    this.innerPending = true;
    requestAnimationFrame(() => {
      this.innerPending = false;
      const s = this.stacks.get(this.focused);
      const values = this.innerStream?.values;
      if (!s?.readouts || !values) return;
      for (const ro of s.readouts.values()) {
        const value = values.get(ro.address);
        if (!Number.isFinite(value)) continue;
        const range = ro.element?.binding?.range ?? null;
        const text = `inner ${formatValue(value, range?.unit ?? null)}`;
        if (text !== ro.shown) {
          ro.text.textContent = text;
          ro.shown = text;
        }
        const position = range ? toPosition(value, range) : 0;
        ro.fill.setAttribute('width', String(Math.max(0, Math.min(1, position)) * (ro.w - 8)));
      }
    });
  }
}
