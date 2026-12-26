// Trace signal (ADR 0030 §1), and showing a part that is asked for.
// A part of <signal-schematic>’s class (ui/controls/schematic.js `withParts`): `this` is the schematic.

import { traceSection } from '../../lib/schematic-sidebar.js';
import { badgeText, behind, parentPath, resolver, splitAddress, startOf, trace, wireKey } from '../../lib/schematic-trace.js';
import { pinOne, unpin } from '../../lib/schematic-open.js';
import { breadcrumbs, chain } from '../../lib/schematic-scene.js';
import { instanceHit, portHit, wireHit } from '../../lib/schematic-hit.js';
import { fit } from '../../lib/schematic-view.js';
import { controlHit } from '../../lib/schematic-controls.js';
import { html, MARGIN_PX } from './shared.js';

/** How long Show in Schematic flashes what it revealed (ms): two pulses, with a margin. */
const SHOWN_FLASH_MS = 1300;

export class TracePart {
  // The trace (ADR 0030 §1).

  /** A trace of `hit` (a pin, a frame's pin, a wire, a box) in `direction` (the last trace's, else both): highlighted, badged, in the sidebar. */
  startTrace(hit, direction = this.traceDirectionLast ?? 'both', depth = this.traceDepthLast ?? 'through') {
    const start = startOf(hit);
    const result = start && this.graph ? trace(this.graph, start, direction, { depth }) : null;
    if (!result) {
      this.say('Nothing to trace there');
      return;
    }
    this.setTrace({ start, direction, depth, result });
    this.revealSide();
  }

  setTrace(tracing) {
    this.tracing = tracing ? { ...tracing, badges: new Map(), resolver: resolver(this.graph) } : null;
    if (tracing) {
      this.traceDirectionLast = tracing.direction;
      this.traceDepthLast = tracing.depth;
    }
    this.traceVersion += 1;
    this.showSide();
    this.schedule();
  }

  /** The trace's direction changed (the sidebar's toggle). */
  traceDirection(direction) {
    const t = this.tracing;
    if (!t || t.direction === direction) return;
    this.setTrace({ ...t, direction, result: trace(this.graph, t.start, direction, { depth: t.depth }) });
  }

  /** The trace's depth changed (the sidebar's toggle, M2.13-2): to the next module, or through modules. */
  traceDepth(depth) {
    const t = this.tracing;
    if (!t || t.depth === depth) return;
    this.setTrace({ ...t, depth, result: trace(this.graph, t.start, t.direction, { depth }) });
  }

  /** The trace computed again on a new `graph` (its start found by name); ended, and said, when its start went. */
  retrace() {
    const t = this.tracing;
    const result = trace(this.graph, t.start, t.direction, { depth: t.depth });
    if (!result) {
      this.say(`Trace ended: ${t.result.label} is no longer in the project`);
      this.tracing = null;
      this.traceVersion += 1;
      return;
    }
    this.tracing = { ...t, result, badges: new Map(), resolver: resolver(this.graph) };
    this.traceVersion += 1;
  }

  endTrace() {
    if (!this.tracing) return;
    this.setTrace(null);
  }

  /**
   * The trace on the elements drawn: `traced` on its wires, pins and boxes
   * (each level's written again only when its elements or the trace
   * changed; a pan writes nothing), `tracing` on the SVG, and the badges.
   */
  applyTrace() {
    const result = this.tracing?.result ?? null;
    this.svg.classList.toggle('tracing', Boolean(result));
    for (const [path, drawn] of this.groups) {
      if (drawn.tracedFor?.version === this.traceVersion && drawn.tracedFor.shown === drawn.shown) continue;
      drawn.tracedFor = { version: this.traceVersion, shown: drawn.shown };
      const wires = result?.wires.get(path);
      // A bundle stays as it is: its traced wires are drawn on their own above it.
      for (const { item, el: wire } of drawn.wireCache.values()) if (item.kind !== 'bundle') wire.classList.toggle('traced', Boolean(wires?.has(wireKey(item.written))));
      // The links across an open composite's edge: traced with their port.
      for (const link of drawn.links.children) link.classList.toggle('traced', Boolean(result?.pins.has(link.dataset.address)));
      for (const { item, el: group } of drawn.nodeCache.values()) {
        let any = false;
        for (const pin of group.querySelectorAll('.pin')) {
          // A collapsed group's pin is traced when any of its members is.
          const on = Boolean(result && (pin.dataset.members ? pin.dataset.members.split(' ').some((a) => result.pins.has(a)) : result.pins.has(pin.dataset.address)));
          pin.classList.toggle('traced', on);
          any ||= on;
        }
        const instance = item.kind === 'instance' && Boolean(result?.instances.has(`${path}/${item.name}`));
        group.classList.toggle('traced', instance || any);
      }
    }
    this.drawLabels();
  }

  /** A trace's summary for composite pin `address` on `side` (`inside`, `outside`), cached per trace. */
  badgeFor(address, side) {
    const t = this.tracing;
    const key = `${side} ${address}`;
    if (!t.badges.has(key)) {
      const answer = behind(this.graph, address, side, t.resolver);
      t.badges.set(key, answer ? badgeText(answer, address, side) : null);
    }
    return t.badges.get(key);
  }

  /** The sidebar's Trace section (above the selection's), or nothing without a trace. */
  traceParts() {
    const model = traceSection(this.tracing?.result ?? null, this.graph);
    if (!model) return [];
    const box = html('section', { className: 'trace' });
    box.setAttribute('aria-label', 'Trace');
    const head = html('div', { className: 'trace-head' });
    const end = html('button', { type: 'button', textContent: '×', title: 'End the trace (Escape)' });
    end.addEventListener('click', () => {
      this.focus({ preventScroll: true });
      this.endTrace();
    });
    head.append(html('h3', { textContent: `Trace: ${model.title}`, title: model.title }), end);
    const toggle = html('div', { className: 'toggle' });
    toggle.setAttribute('role', 'group');
    toggle.setAttribute('aria-label', 'Direction');
    for (const d of model.directions) {
      const button = html('button', { type: 'button', textContent: d.label, title: d.title });
      button.setAttribute('aria-pressed', String(d.on));
      button.addEventListener('click', () => {
        this.focus({ preventScroll: true });
        this.traceDirection(d.id);
      });
      toggle.append(button);
    }
    const depths = html('div', { className: 'toggle' });
    depths.setAttribute('role', 'group');
    depths.setAttribute('aria-label', 'Depth');
    for (const d of model.depths) {
      const button = html('button', { type: 'button', textContent: d.label, title: d.title });
      button.setAttribute('aria-pressed', String(d.on));
      button.addEventListener('click', () => {
        this.focus({ preventScroll: true });
        this.traceDepth(d.id);
      });
      depths.append(button);
    }
    box.append(head, html('div', { className: 'subtitle', textContent: model.subtitle }), toggle, depths);
    for (const note of model.notes) box.append(html('div', { className: 'note', textContent: note }));
    for (const side of model.sides) {
      box.append(html('h4', { textContent: `${side.title} (${side.counted ?? side.count})` }));
      if (!side.endpoints.length) box.append(html('div', { className: 'subtitle', textContent: side.empty }));
      for (const e of side.endpoints) {
        const row = html('div', { className: e.open ? 'end open' : 'end' });
        row.append(this.revealLink(e.label, e.reveal), html('span', { className: 'what', textContent: e.note }));
        box.append(row);
      }
    }
    box.append(html('h4', { textContent: 'By level' }));
    for (const level of model.levels) {
      // A long trace's levels start collapsed, but the start's (M2.13-2).
      const details = html('details', { open: !level.collapsed });
      const summary = html('summary');
      summary.append(this.revealLink(level.label, level.reveal), html('span', { className: 'count', textContent: level.count }));
      details.append(summary);
      const list = html('ul', { className: 'tree' });
      for (const inst of level.children) {
        const item = html('li');
        item.append(this.revealLink(inst.label, inst.reveal), html('span', { className: 'count', textContent: inst.note ?? '' }));
        const pins = html('ul', { className: 'tree' });
        for (const pin of inst.children) {
          const li = html('li');
          // The signal's path (2026-10-21): it leaves an output `label →` and enters an input `→ label`.
          const link = this.revealLink(pin.direction === 'out' ? `${pin.label} →` : `→ ${pin.label}`, pin.reveal);
          link.classList.add(`role-${pin.role}`);
          li.append(link);
          pins.append(li);
        }
        item.append(pins);
        list.append(item);
      }
      details.append(list);
      box.append(details);
    }
    return [box];
  }

  /** A link that reveals `target` (a Trace section node's `reveal`). */
  revealLink(label, target) {
    const button = html('button', { type: 'button', className: 'link', textContent: label, title: `Show ${label}` });
    button.addEventListener('click', () => {
      this.focus({ preventScroll: true });
      this.reveal(target);
    });
    return button;
  }

  /**
   * `target` (`{kind: 'level' | 'instance' | 'pin', path | address}`) shown:
   * the composites on its way opened (as a double-click opens them), the
   * view in its level's coordinates around it, and an instance or a pin
   * selected. A pin of the composite whose inside is shown is shown as its
   * frame's pin there; any other at the level of its box.
   */
  reveal(target) {
    if (!this.graph) return;
    const shown = this.drawn ? breadcrumbs(this.drawn).at(-1).path : '';
    let path;
    let pick = null;
    if (target.kind === 'level') path = target.path;
    else if (target.kind === 'instance') {
      path = parentPath(target.address);
      pick = { name: target.address.slice(target.address.lastIndexOf('/') + 1) };
    } else {
      const at = splitAddress(target.address);
      if (!at) return;
      // `side` (Go inside, Go outside): a composite's port as its frame's pin inside it, or as its box's pin around it.
      const inside = target.side ? target.side === 'frame' : at.instance === shown && shown !== '';
      // Going outside closes what a double-click or a reveal held open there, so its box's pins show.
      if (target.side === 'box') this.pinned = unpin(this.pinned, at.instance);
      path = inside ? at.instance : parentPath(at.instance);
      pick = inside ? { frame: true, port: at.port } : { name: at.instance.slice(at.instance.lastIndexOf('/') + 1), port: at.port };
    }
    const links = chain((level) => this.layoutOf(level), path);
    if (!links) {
      this.say(`Cannot show ${target.address ?? target.path}: its level is not drawn`);
      return;
    }
    const entry = links.at(-1);
    // Every composite on the way stays open (Escape or a breadcrumb closes
    // them); those an earlier reveal opened off this way close.
    const way = new Set(links.slice(1).map((link) => link.path));
    for (const path of this.revealPinned ?? []) if (!way.has(path)) this.pinned.delete(path);
    this.revealPinned = new Set([...way].filter((path) => !this.pinned.has(path) || this.revealPinned?.has(path)));
    for (const path of way) this.pinned = pinOne(this.pinned, path);
    let rect = entry.layout.bounds;
    let hit = null;
    if (pick) {
      const node = entry.layout.nodes.find((n) => (pick.frame ? n.kind !== 'instance' && [...n.ins, ...n.outs].some((p) => p.name === pick.port) : n.kind === 'instance' && n.name === pick.name));
      if (node) {
        const pin = pick.port ? [...node.ins, ...node.outs].find((p) => p.name === pick.port) : null;
        hit = pin ? portHit(entry, node, pin) : pick.port ? null : instanceHit(entry, node);
        // Around the pin, or the box, at a readable size (pins about 20 px
        // apart, so their badges read): a few boxes' room on each side.
        const w = Math.max(node.w * 5, 800);
        const h = pin ? 440 : Math.max(node.h * 1.3, 440);
        const c = pin ?? { x: node.x + node.w / 2, y: node.y + node.h / 2 };
        rect = { x: c.x - w / 2, y: c.y - h / 2, w, h };
      }
    }
    const view = fit(rect, this.viewport, MARGIN_PX);
    this.view = { ...view, path };
    this.keepSideScroll = true;
    if (hit) this.select([hit]);
    else this.schedule();
  }

  /**
   * Whether `address` (an instance's, a pin's or a parameter's) can be
   * shown: its level reached through composites of `graph` (not inside a
   * library composite), its box there, and its pin.
   */
  revealable(address) {
    if (!this.graph || !address) return false;
    const at = splitAddress(address);
    const instance = at ? at.instance : address;
    const links = chain((level) => this.layoutOf(level), parentPath(instance));
    const node = links?.at(-1).layout.nodes.find((n) => n.kind === 'instance' && n.name === instance.slice(instance.lastIndexOf('/') + 1));
    if (!node) return false;
    return !at || [...node.ins, ...node.outs].some((p) => p.name === at.port);
  }

  /**
   * Show in Schematic (Signal.app's context menu, 2026-10-29): `subject`
   * (`{kind: 'instance' | 'pin', address}` or `{kind: 'wire', from, to}`)
   * revealed (`reveal`) and selected with its wires (a pin's connections at
   * its level; a wire's two ends), then flashed. Returns whether it was found.
   */
  revealAddress(subject) {
    const wire = subject?.kind === 'wire';
    const start = wire ? [subject.from, subject.to].find((a) => this.revealable(a)) : subject?.address;
    if (!start || !this.revealable(start)) return false;
    const pin = Boolean(splitAddress(start));
    // Its tab just shown: the drawing area's size now, not the hidden tab's 0×0.
    this.measure();
    this.reveal({ kind: pin ? 'pin' : 'instance', address: start });
    const hit = this.selected.length === 1 ? this.selected[0] : null;
    if (!hit) return false;
    if (hit.kind === 'port') {
      const entry = { path: hit.path, level: hit.level };
      const layout = this.layoutOf(hit.level);
      const wires = (layout?.wires ?? []).map((w) => wireHit(entry, w)).filter((w) => (wire ? w.from === subject.from && w.to === subject.to : w.from === hit.address || w.to === hit.address));
      const ends = [];
      if (wire && wires.length) {
        for (const side of ['from', 'to']) {
          const end = wires[0].wire[side];
          const node = layout.nodes.find((n) => n.id === end.node);
          const port = (side === 'from' ? node?.outs : node?.ins)?.find((p) => p.name === end.port);
          if (port) ends.push(portHit(entry, node, port));
        }
      }
      // The panel controls that bind the pin (ui/lib/schematic-controls.js) are shown with it.
      const controls = wire ? [] : (layout?.nodes ?? []).filter((n) => n.kind === 'control' && n.binds.some((b) => b.address === hit.address)).map((n) => controlHit(entry, n));
      if (wires.length || controls.length) this.select(wire ? [...wires.slice(0, 1), ...ends] : [hit, ...controls, ...wires]);
    }
    this.flashSelection();
    return true;
  }

  /** The selection flashed for a moment (`shown-flash` on the drawing: the marks pulse, or fade with reduced motion). */
  flashSelection() {
    clearTimeout(this.flashTimer);
    this.svg.classList.remove('shown-flash');
    void this.svg.getBoundingClientRect?.();
    this.svg.classList.add('shown-flash');
    this.flashTimer = setTimeout(() => this.svg.classList.remove('shown-flash'), SHOWN_FLASH_MS);
  }
}
