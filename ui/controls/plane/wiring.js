// The plane’s Wiring level (ADR 0051 §7): the focused Stack from behind drawn, its free pins quiet, the pin under the pointer named, the plane scrolled under a dragged cable.
// A part of <signal-plane>’s class (ui/controls/plane.js `withParts`): `this` is the plane.

import { instrumentTitle } from '../../lib/plane-instruments.js';
import { pinPlaces } from '../../lib/plane-layout.js';
import { fitText } from '../../lib/schematic-controls.js';
import { edgeScroll, panBy, toPlane } from '../../lib/plane-zoom.js';
import { polylinePath, wiringLayout, wiringModel } from '../../lib/plane-wiring.js';
import { automations, engineOf, innerAddress } from '../../lib/plane-control.js';
import { packageOf } from '../../lib/plane-package.js';
import { visibleIds } from '../../lib/plane-hit.js';
import { CORNERS, hide, html, layoutKey, opacity, show, svg } from './shared.js';

export class WiringPart {
  // The Wiring level: the focused Stack from behind (ui/lib/plane-wiring.js), laid out when it first shows, kept per graph and layout.

  /** The focused Stack's Wiring model (`wiringModel`: each instrument's ports and the cables between them), once per graph, Stack layout and ownership. */
  wiringModelNow(s, stack) {
    const pins = this.model.pins.get(stack.name) ?? [];
    // What it depends on: the structure, the Stack's layout, and who holds what (the panel's binds, the Stacks).
    const key = `${this.graphKey}\n${layoutKey(s.layout)}\n${s.key}\n${JSON.stringify([[...this.model.owner], [...this.model.stackOf], pins])}`;
    if (s.wiringModel?.key === key) return s.wiringModel;
    // Only the instruments laid out (measured): an entry without a rectangle has no ports to draw.
    const laid = { ...stack, instruments: s.layout.rects.map((r) => r.entry) };
    const model = wiringModel(laid, this.model.owner, this.model.stackOf, this.graph?.top?.instances ?? [], this.graph?.top?.connections ?? [], pins);
    s.wiringModel = { key, model, pins };
    return s.wiringModel;
  }

  /**
   * The focused Stack's engine packages (ui/lib/plane-package.js, the owner's decision of 2026-11-03): each instrument's
   * audio engine as one package, at the same place with the same pins on the Wiring, Control and Engine layers, which all
   * draw these. Laid out once per graph, Stack layout, ownership, panel and titles (the controls measured then, once:
   * a layout read only when the key changes, never per frame); `{key, map: Map(entry → package), fronts: Map(entry →
   * {controls, blocked, autos, inner, measured})}`, or null.
   */
  packagesNow() {
    const stack = this.model?.plane.stacks.find((x) => x.name === this.focused);
    const s = this.stacks.get(this.focused);
    if (!stack || !s?.layout || !this.graph) return null;
    // Once per frame (every layer and hit test asks): the key is built again only when the frame or what it reads changed.
    const memo = { frame: this.renders ?? 0, model: this.model, graph: this.graph, layout: s.layout, stackKey: s.key, cards: this.cards };
    if (s.packages && s.packagesMemo && Object.keys(memo).every((name) => s.packagesMemo[name] === memo[name])) return s.packages;
    s.packagesMemo = memo;
    const wiring = this.wiringModelNow(s, stack);
    const titles = s.layout.rects.map((r) => instrumentTitle(r.entry, this.cards));
    const key = `${wiring.key}\n${titles.join('\n')}`;
    if (s.packages?.key === key) return s.packages;
    const map = new Map();
    const fronts = new Map();
    s.layout.rects.forEach((r, i) => {
      const front = this.measureFront(s.cards.get(r.entry), r, r.entry);
      const ports = wiring.model.ports.get(r.entry) ?? { ins: [], outs: [] };
      fronts.set(r.entry, front);
      map.set(r.entry, packageOf({ rect: { x: r.x, y: r.y, w: r.w, h: r.h }, controls: front.controls, blocked: front.blocked, engine: engineOf(r.entry, this.model.owner), autos: front.autos, inner: front.inner, ins: ports.ins, outs: ports.outs, title: titles[i] }));
    });
    // A card not laid out yet (measured null) is measured again on the next frame: its key says so, so nothing is kept for it.
    const unmeasured = [...fronts].filter(([, f]) => !f.measured).map(([entry]) => entry);
    s.packages = { key: unmeasured.length ? `${key}\nunmeasured ${unmeasured.join(' ')}` : key, map, fronts };
    return s.packages;
  }

  /** An instrument's front panel as its package and its Control plane need it: its controls measured, their automation and inner values. */
  measureFront(card, r, entry) {
    const measured = card ? this.measureControls(card, r) : null;
    const controls = measured?.controls ?? [];
    const binds = controls.filter((c) => c.writes).flatMap((c) => c.binds);
    const inner = new Map();
    for (const b of binds) {
      const a = innerAddress(b, this.graph);
      if (a) inner.set(b, a);
    }
    return { measured: Boolean(measured), controls, blocked: measured?.blocked ?? [], autos: automations({ entry, binds, owner: this.model.owner, graph: this.graph }), inner };
  }

  /** The focused Stack's Wiring drawing, or null (laid out and drawn once per graph, Stack layout and packages). */
  wiringNow() {
    const s = this.stacks.get(this.focused);
    const packages = this.packagesNow();
    if (!packages || !s?.wiringModel) return null;
    if (s.wiring?.key === packages.key) return s.wiring;
    const t0 = performance.now();
    const { model, pins } = s.wiringModel;
    const places = pinPlaces(pins, s.layout.rects);
    const pinYs = new Map(places.map((p) => [`${p.side} ${p.address}`, p.y]));
    const layout = wiringLayout(model, s.layout, pinYs, packages.map);
    s.wiring = { key: packages.key, layout, pins: places, packages: packages.map, ms: performance.now() - t0 };
    this.drawWiring(s, s.wiring);
    return s.wiring;
  }

  /**
   * An engine package drawn (ui/lib/plane-package.js `packageOf`'s, plane units), the same at every layer (`layer` its
   * class): its body, its title band, its signal pins and their labels, each with a hover title (`note` the body's).
   * `{g, pins: Map(id → element), labels, pinsGroup}`: an inside drawn in it goes before `labels` (under the pins).
   */
  drawPackage(pkg, layer, note) {
    const g = svg('g', { class: `pkg pkg-${layer}` });
    const body = svg('rect', { class: 'pkg-body', x: pkg.x, y: pkg.y, width: pkg.w, height: pkg.h, rx: 6 });
    body.append(svg('title', {}, note));
    g.append(body);
    // The title band and its text in proportion to a shrunk package's (11 plane units in a full one).
    const inset = Math.min(4, pkg.head.h / 6);
    const size = Math.min(11, pkg.head.h * 0.45);
    g.append(svg('rect', { class: 'pkg-top', x: pkg.x + inset, y: pkg.y + inset, width: Math.max(0, pkg.w - 2 * inset), height: Math.max(0, pkg.head.h - 2 * inset), rx: 3 }));
    g.append(svg('text', { class: 'pkg-title', x: pkg.x + 3 * inset, y: pkg.y + pkg.head.h / 2 + size * 0.36, 'font-size': size.toFixed(2) }, fitText(`ENGINE · ${pkg.names.join(', ') || 'no instances'}`, Math.max(4, Math.floor((pkg.w - 6 * inset) / (size * 0.64))))));
    const labels = svg('g', { class: 'pkg-labels' });
    const pinsGroup = svg('g', { class: 'pkg-pins' });
    const pins = new Map();
    // Every pin by the port it stands for: a selection's net marks it (`markSelection`).
    const marks = [];
    // A shrunk package's pins closer: their dots and labels in proportion (a full one's pitch is 24).
    const radius = Math.min(5, pkg.pitch * 0.38);
    const small = pkg.pitch < 20 ? { style: `font-size: ${(pkg.pitch * 0.7).toFixed(2)}px` } : {};
    for (const p of [...pkg.ins, ...pkg.outs]) {
      const dot = svg('circle', { class: `pkg-pin k-${p.kind}${p.connected === false ? '' : ' connected'}`, cx: p.x, cy: p.y, r: +radius.toFixed(2), 'data-id': p.id });
      dot.append(svg('title', {}, `${p.address} (${p.kind} ${p.side === 'in' ? 'input' : 'output'}): a pin of ${pkg.title}’s engine`));
      pinsGroup.append(dot);
      pins.set(p.id, dot);
      dot.netAddress = p.address;
      marks.push(dot);
      labels.append(svg('text', { class: p.connected === false ? 'pkg-pin-label free' : 'pkg-pin-label', x: p.side === 'in' ? p.x + 2 * radius : p.x - 2 * radius, y: p.y + 4, 'text-anchor': p.side === 'in' ? 'start' : 'end', ...small }, p.label));
    }
    // Its control pins at every layer (the owner's, 2026-11-04): the bound parameters on its connector, the automation
    // sources under its outputs. The Control layer draws its own over them, with its legs and wires and their hit tests.
    if (layer !== 'control') {
      const small = Math.min(3.5, radius * 0.7);
      for (const p of pkg.params) {
        const dot = svg('circle', { class: 'pkg-param', cx: p.x, cy: p.y, r: +small.toFixed(2) });
        dot.append(svg('title', {}, `${p.address}: a bound parameter of ${pkg.title}’s engine (its control at the Control layer)`));
        pinsGroup.append(dot);
        Object.assign(dot, { netAddress: p.address, netOnly: true });
        marks.push(dot);
      }
      for (const p of pkg.autos) {
        const dot = svg('circle', { class: 'pkg-auto', cx: p.x, cy: p.y, r: +(radius * 0.8).toFixed(2) });
        dot.append(svg('title', {}, `${p.address}: automation out of ${pkg.title}’s engine into a control`));
        pinsGroup.append(dot);
        Object.assign(dot, { netAddress: p.address, netOnly: true });
        marks.push(dot);
      }
    }
    g.append(labels, pinsGroup);
    return { g, pins, labels, pinsGroup, marks };
  }

  drawWiring(s, wiring) {
    const { layout } = wiring;
    const root = svg('g', { transform: 'translate(-2 -2)' });
    const cables = svg('g', { class: 'w-cables' });
    const elements = new Map();
    const items = [];
    s.wiringGroups = new Map();
    s.netMarks = { ...s.netMarks, wiring: [] };
    // Bottom up: the instruments' faint boxes, the cables (a cable runs into its box to its pin), the packages over them.
    const boxes = svg('g', { class: 'w-boxes' });
    const packages = svg('g', { class: 'w-packages' });
    // The packages' pins by port id: a port is its package's pin (the same at Control and the Engine).
    const pinElements = new Map();
    for (const b of layout.boxes) {
      const g = svg('g', { 'data-entry': b.entry });
      const front = svg('g', { 'data-entry': b.entry });
      const rect = svg('rect', { class: 'w-box', x: b.x, y: b.y, width: b.w, height: b.h, rx: 6 });
      g.append(rect, svg('text', { class: 'w-title', x: b.x + 16, y: b.y + 26 }, instrumentTitle(b.entry, this.cards).toUpperCase()));
      const pkg = wiring.packages.get(b.entry);
      if (pkg) {
        const drawn = this.drawPackage(pkg, 'wiring', `${pkg.title}’s audio engine: its cables end on its pins (the same at Control and the Engine; zoom in at the Engine to see its inside)`);
        front.append(drawn.g);
        for (const [id, element] of drawn.pins) pinElements.set(id, element);
        s.netMarks.wiring.push(...drawn.marks);
      }
      s.wiringGroups.set(b.entry, [g, front]);
      boxes.append(g);
      packages.append(front);
      const id = `box ${b.entry}`;
      elements.set(id, rect);
      items.push({ kind: 'box', id, entry: b.entry, x: b.x, y: b.y, w: b.w, h: b.h });
    }
    for (const c of layout.cables) {
      const path = svg('path', { class: `w-cable k-${c.kind}`, d: polylinePath(c.points, 6, CORNERS), 'data-id': c.id });
      path.append(svg('title', {}, `${c.from} → ${c.to} (${c.kind})${c.b.edge || c.a.edge ? ', through the Stack’s edge' : ''}`));
      cables.append(path);
      for (const j of c.junctions) cables.append(svg('circle', { class: `w-junction k-${c.kind}`, cx: j.x, cy: j.y, r: 3.5 }));
      elements.set(c.id, path);
      items.push({ kind: 'cable', id: c.id, cable: c, points: c.points });
    }
    root.append(boxes, cables, packages);
    for (const p of layout.ports) {
      let dot = pinElements.get(p.id);
      if (!dot) {
        // No package pin for it (an instrument whose package is not laid out): a port on the box's edge.
        const g = s.wiringGroups.get(p.entry)?.[1] ?? root;
        dot = svg('circle', { class: `w-port k-${p.kind}`, cx: p.x, cy: p.y, r: 5, 'data-id': p.id });
        dot.append(svg('title', {}, `${p.address} (${p.kind} ${p.side === 'in' ? 'input' : 'output'})`));
        g.append(dot, svg('text', { class: 'w-port-label', x: p.side === 'in' ? p.x + 10 : p.x - 10, y: p.y + 4, 'text-anchor': p.side === 'in' ? 'start' : 'end' }, p.label));
      }
      elements.set(p.id, dot);
      items.push({ kind: 'port', id: p.id, port: p, x: p.x, y: p.y });
    }
    // The Stack's edge pins: where the Setup level's cables leave (ADR 0051 §7), at the rectangle's edge.
    for (const pin of wiring.pins) {
      const x = pin.side === 'out' ? layout.bounds.w : 0;
      const id = `edge ${pin.side} ${pin.address}`;
      const dot = svg('circle', { class: `w-edge ${pin.side}`, cx: x, cy: pin.y, r: 6 });
      dot.append(svg('title', {}, `the Stack’s edge: ${pin.address} ${pin.side === 'out' ? '→' : '←'} ${pin.outside.join(', ')}`));
      root.append(dot);
      elements.set(id, dot);
      items.push({ kind: 'edge', id, pin, x, y: pin.y });
    }
    s.wiringSvg.replaceChildren(root);
    s.wiringItems = items;
    s.wiringElements = elements;
    s.wiringShown = null;
    this.markSelection();
    this.markNear();
  }

  /** The instruments whose free pins show: the one under the pointer and the selected one. */
  markNear() {
    const s = this.stacks.get(this.focused);
    const selected = this.selection?.kind === 'instrument' ? this.selection.entry : this.selection?.kind === 'port' ? s?.wiringItems?.find((i) => i.kind === 'port' && i.port.address === this.selection.address)?.port.entry : null;
    for (const [entry, groups] of s?.wiringGroups ?? []) for (const g of groups) g.classList?.toggle('near', entry === this.nearEntry || entry === selected);
    s?.wiringSvg?.classList?.toggle('cabling', Boolean(this.gesture?.moved));
  }

  /** What the pointer is over at the Wiring level, when nothing is dragged: its instrument's free pins shown, a pin named beside it. */
  hover(event) {
    const at = this.point(event);
    const over = this.editedLevel() === 'wiring' && !this.overEditor(event) && !event.composedPath().includes(this.bar) ? this.hitAt(at) : null;
    const entry = over?.kind === 'box' ? over.entry : over?.kind === 'port' ? over.port.entry : null;
    if (entry !== this.nearEntry) {
      this.nearEntry = entry;
      this.markNear();
    }
    this.pinTag(over?.kind === 'port' ? over.port : null, at);
  }

  /** The name of `port` beside the pointer (`at`), in screen px: readable at every zoom; null takes it away. */
  pinTag(port, at) {
    if (!port) {
      this.tag?.remove();
      this.tag = null;
      return;
    }
    if (!this.tag) {
      this.tag = html('div', { className: 'pin-tag' });
      this.stage.append(this.tag);
    }
    const text = `${port.address} (${port.kind} ${port.side === 'in' ? 'input' : 'output'})`;
    if (this.tag.textContent !== text) this.tag.textContent = text;
    this.tag.style.left = `${Math.max(8, Math.min(at.x + 14, this.viewport.w - this.tag.offsetWidth - 8))}px`;
    this.tag.style.top = `${Math.max(8, Math.min(at.y + 16, this.viewport.h - this.tag.offsetHeight - 8))}px`;
  }

  /** While a cable is dragged near the stage's edge the plane scrolls under it: the far end of a cable need not be on the stage. */
  scrollAtEdge(at) {
    this.edgeAt = at;
    if (this.edgeFrame || !globalThis.requestAnimationFrame) return;
    let last = performance.now();
    const step = (now) => {
      this.edgeFrame = null;
      if (!this.gesture?.moved && !this.cableDrag?.moved) return;
      const { dx, dy } = edgeScroll(this.edgeAt, this.viewport, Math.min(0.05, Math.max(0, now - last) / 1000));
      last = now;
      if (dx || dy) {
        this.setView(panBy(this.view, dx, dy));
        this.dragged(this.edgeAt);
      }
      this.edgeFrame = requestAnimationFrame(step);
    };
    this.edgeFrame = requestAnimationFrame(step);
  }

  renderWiring(fades) {
    const s = this.stacks.get(this.focused);
    if (!s) return;
    if (!(fades.board > 0 || fades.openWiring > 0)) return hide(s.wiringSvg);
    const wiring = this.wiringNow();
    if (!wiring) return hide(s.wiringSvg);
    show(s.wiringSvg);
    for (const [entry, groups] of s.wiringGroups) for (const g of groups) opacity(g, entry === this.opened ? fades.openWiring : fades.board);
    opacity(s.wiringSvg.querySelector('.w-cables'), fades.board);
    this.cull(s, s.wiringItems, s.wiringElements, 'wiringShown');
  }

  /** Culling: the items of a drawing off the stage are hidden (their elements kept), recomputed only when what is on it changes. */
  cull(s, items, elements, key) {
    const rect = this.focusRect();
    if (!rect || !items) return;
    const a = toPlane(this.view, { x: 0, y: 0 });
    const b = toPlane(this.view, { x: this.viewport.w, y: this.viewport.h });
    const shown = visibleIds(items, { x: a.x - rect.x, y: a.y - rect.y, w: b.x - a.x, h: b.y - a.y }, 24 / this.view.k);
    const before = s[key];
    for (const item of items) {
      const on = shown.has(item.id);
      if (before && before.has(item.id) === on) continue;
      const element = elements.get(item.id);
      if (element) element.style.display = on ? '' : 'none';
    }
    s[key] = shown;
  }
}
