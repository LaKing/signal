// The plane’s layout and its Setup level: the Stacks and this machine’s peripherals placed and drawn, the Setup’s cables dragged (ADR 0051 §3, §9).
// A part of <signal-plane>’s class (ui/controls/plane.js `withParts`): `this` is the plane.

import { graphGeneration, named } from '../../lib/opening.js';
import { PU } from '../../lib/plate.js';
import { instrumentTitle } from '../../lib/plane-instruments.js';
import { cableDrop, clockBadge, channelSummary, endpointLabel } from '../../lib/plane-peripherals.js';
import { BOX_PU, OTHERS_PU, TEXT, TRAY_LINE_PU, capChars, boxPorts, cablePath, othersBoxes, pinPlaces, planeLayout, stackLayout } from '../../lib/plane-layout.js';
import { fitText } from '../../lib/schematic-controls.js';
import { fitAll } from '../../lib/plane-zoom.js';
import { OTHERS_KEY, html, svg } from './shared.js';

export class SetupPart {
  // The layout: rectangles in plane units, a function of the files and the measured panels only.

  relayout() {
    if (!this.model) return;
    const stacks = [];
    for (const stack of this.model.plane.stacks) {
      const s = this.stacks.get(stack.name);
      if (!s) continue;
      const sizes = stack.instruments.filter((e) => s.sizes.has(e)).map((e) => s.sizes.get(e));
      s.layout = stackLayout(stack, sizes);
      stacks.push({ name: stack.name, at: stack.at, size: { w: s.layout.w, h: s.layout.h } });
    }
    this.layout = planeLayout({ stacks, boxes: this.model.boxes, tray: this.model.unstacked.length, others: { count: this.model.others.length, expanded: this.othersOpen } });
    for (const stack of this.model.plane.stacks) {
      const s = this.stacks.get(stack.name);
      const rect = this.layout.stacks.get(stack.name);
      if (!s || !rect) continue;
      Object.assign(s.element.style, { left: `${rect.x}px`, top: `${rect.y}px`, width: `${rect.w}px`, height: `${rect.h}px` });
      s.head.style.height = `${s.layout.top}px`;
      s.rack.replaceChildren(
        ...s.layout.rects.map((r) => {
          const blank = html('div', { className: `plate-blank${r.wide ? ' wide' : ''}`, title: r.wide ? `${instrumentTitle(r.entry, this.cards)} is wider than the Stack: scaled down whole` : '' });
          Object.assign(blank.style, { left: `${r.x - 2}px`, top: `${r.y - 2}px`, width: `${r.w}px`, height: `${r.h}px` });
          return blank;
        }),
      );
      for (const r of s.layout.rects) {
        const element = s.cards.get(r.entry);
        if (!element) continue;
        element.style.left = `${r.panel.x - 2}px`;
        element.style.top = `${r.panel.y - 2}px`;
        element.style.transform = r.panel.scale < 1 ? `scale(${r.panel.scale})` : '';
      }
    }
    this.drawSetup();
    // Until the person moves the view, it is the whole Setup, fitted again as the panels are measured and the peripherals read.
    if (!this.touched && this.viewport.w > 0 && this.layout.stacks.size) {
      this.fitted = true;
      this.view = fitAll(this.layout.bounds, this.viewport);
    }
    this.render();
  }

  /** The Setup level's drawing: peripherals, edge pins, role endpoints, cables, the unstacked tray (plane units). */
  drawSetup() {
    const { bounds } = this.layout;
    const pad = 400;
    const box = { x: bounds.x - pad, y: bounds.y - pad, w: bounds.w + 2 * pad, h: bounds.h + 2 * pad };
    for (const layer of [this.cableSvg, this.setupSvg]) {
      Object.assign(layer.style, { left: `${box.x}px`, top: `${box.y}px`, width: `${box.w}px`, height: `${box.h}px` });
      layer.setAttribute('viewBox', `${box.x} ${box.y} ${box.w} ${box.h}`);
    }
    const groups = { cables: svg('g'), boxes: svg('g'), pins: svg('g') };
    const pinAt = new Map();
    // What a cable drag can start from or land on (plane units).
    this.hits = { pins: [], ports: [], ends: [], captures: [] };
    for (const stack of this.model.plane.stacks) {
      const s = this.stacks.get(stack.name);
      const rect = this.layout.stacks.get(stack.name);
      if (!s?.layout || !rect) continue;
      for (const pin of pinPlaces(this.model.pins.get(stack.name) ?? [], s.layout.rects)) {
        const x = rect.x + (pin.side === 'out' ? rect.w : 0);
        const y = rect.y + pin.y;
        pinAt.set(`${stack.name} ${pin.side} ${pin.address}`, { x, y });
        if (pin.side === 'out') this.hits.pins.push({ stack: stack.name, pin, x, y });
        const g = svg('g', { 'data-pin': pin.address });
        g.append(svg('circle', { class: `pin ${pin.side}`, cx: x, cy: y, r: 10 }));
        const label = `${instrumentTitle(pin.instrument, this.cards)} · ${pin.label}`;
        g.append(svg('text', { class: 'pin-label', x: pin.side === 'out' ? x + 18 : x - 18, y: y + 48, 'text-anchor': pin.side === 'out' ? 'start' : 'end' }, label));
        groups.pins.append(g);
      }
    }
    const portAt = new Map();
    const captureAt = new Map();
    for (const b of this.model.boxes) {
      const r = this.layout.boxes.get(b.key);
      if (!r) continue;
      const g = svg('g', { 'data-device': b.key });
      g.append(svg('rect', { class: `box${b.present ? '' : ' absent'}`, x: r.x, y: r.y, width: r.w, height: r.h, rx: 10 }));
      // The texts stand where their caps (TEXT) fit: a note takes the kind's line.
      const inner = r.w - 48;
      // ADR 0052 phase 4: the clock badge (the clock device, an adapted output or input) on the kind's line, right.
      // In place of the kind (a note, "not present", comes first).
      const badge = clockBadge(b, { main: this.model.main, devices: this.devices });
      if (b.note) g.append(svg('text', { class: 'box-note', x: r.x + 24, y: r.y + 42 }, fitText(b.note, capChars(TEXT.kind, inner))));
      else if (badge) {
        const t = svg('text', { class: `box-badge ${badge.state}`, x: r.x + 24, y: r.y + 42 }, fitText(badge.text, capChars(TEXT.kind, inner)));
        t.append(svg('title', {}, badge.title));
        g.append(t);
      } else g.append(svg('text', { class: 'box-kind', x: r.x + 24, y: r.y + 42 }, 'AUDIO DEVICE'));
      const title = svg('text', { class: 'box-title', x: r.x + 24, y: r.y + 96 }, fitText(b.name, capChars(TEXT.title, inner)));
      title.append(svg('title', {}, b.name));
      g.append(title);
      const ports = boxPorts(b);
      // Each edge's ports in its own half: playback (our inputs) on the left, capture (our outputs) on the right.
      const half = (ports.inputs.length && ports.outputs.length ? r.w / 2 : r.w) - 9;
      const bound = this.model.bindings.filter((x) => x.device === b.key);
      for (const p of ports.inputs) {
        const roles = bound.filter((x) => x.channels.some((c) => p.channels.includes(c)));
        const rect = svg('rect', { class: `port${roles.length ? ' bound' : ''}`, x: r.x + 6, y: r.y + p.y + 3, width: half, height: p.h - 6, rx: 4, 'data-port': `${b.key} ${p.key}` });
        g.append(rect);
        if (b.present) this.hits.ports.push({ box: b.key, port: p, rect, x: r.x - 24, y: r.y + p.y, w: half + 30, h: p.h, jacks: p.pins.map((pin) => ({ channel: pin.channel, y: r.y + pin.y })) });
        g.append(svg('text', { class: 'port-name', x: r.x + 24, y: r.y + p.y + 44 }, p.name));
        if (roles.length) {
          const said = roles.map(endpointLabel).join(', ');
          const text = svg('text', { class: 'port-role', x: r.x + 24, y: r.y + p.y + 84 }, fitText(said, capChars(TEXT.role, half - 24)));
          // A conversion's whole line (ADR 0038 §5.8), however narrow the port.
          text.append(svg('title', {}, said));
          g.append(text);
        }
        for (const pin of p.pins) {
          portAt.set(`${b.key} ${pin.channel}`, { x: r.x, y: r.y + pin.y });
          const on = roles.some((x) => x.channels.includes(pin.channel));
          // A row of many channels draws only the jacks a role uses.
          if (!p.rest || on) g.append(svg('circle', { class: `jack${on ? ' bound' : ''}`, cx: r.x, cy: r.y + pin.y, r: 8 }));
        }
      }
      for (const p of ports.outputs) {
        g.append(svg('rect', { class: 'port', x: r.x + r.w - 6 - half, y: r.y + p.y + 3, width: half, height: p.h - 6, rx: 4 }));
        g.append(svg('text', { class: 'port-name', x: r.x + r.w - 24, y: r.y + p.y + 44, 'text-anchor': 'end' }, p.name));
        for (const pin of p.pins) captureAt.set(`${b.key} ${pin.channel}`, { x: r.x + r.w, y: r.y + pin.y });
        const on = (pin) => this.model.through.some((t) => t.from.device === b.key && t.from.channel === pin.channel);
        // A row of many channels draws only the jacks a cable uses.
        for (const pin of p.pins) if (!p.rest || on(pin)) g.append(svg('circle', { class: `jack${on(pin) ? ' bound' : ''}`, cx: r.x + r.w, cy: r.y + pin.y, r: 8 }));
        // A capture jack starts a cable (ADR 0038 §7): its input played on a device's output.
        if (b.present && !p.rest) for (const pin of p.pins) this.hits.captures.push({ box: b.key, port: { ...p, channels: [pin.channel] }, x: r.x + r.w, y: r.y + pin.y });
      }
      groups.boxes.append(g);
    }
    if (this.layout.others) groups.boxes.append(this.drawOthers(this.layout.others));
    // A role not heard on this machine: a hollow endpoint under the Stack (ADR 0051 §3).
    const primary = this.model.plane.stacks[0];
    const primaryRect = primary ? this.layout.stacks.get(primary.name) : null;
    let unheard = 0;
    for (const b of this.model.bindings) {
      if (b.device || !primaryRect) continue;
      // Under the Stack, clear of the device boxes beside it (the owner's, 2026-11-07), its cable into its right end.
      const x = primaryRect.x + primaryRect.w - 680;
      const y = primaryRect.y + primaryRect.h + 80 + unheard++ * 136;
      const end = { x: x + 640, y: y + 56 };
      groups.boxes.append(svg('rect', { class: 'endpoint', x, y, width: 640, height: 112, rx: 56 }));
      groups.boxes.append(svg('text', { class: 'endpoint-text', x: x + 40, y: y + 48 }, fitText(`${endpointLabel(b)} (${b.endpoint})`, capChars(TEXT.port, 560))));
      groups.boxes.append(svg('text', { class: 'endpoint-text', x: x + 40, y: y + 92 }, b.note));
      for (const stack of this.model.plane.stacks) {
        for (const pin of this.model.pins.get(stack.name) ?? []) {
          if (pin.side !== 'out' || !b.ports.some((p) => pin.outside.includes(p))) continue;
          const a = pinAt.get(`${stack.name} out ${pin.address}`);
          if (!a) continue;
          // Out of the pin to the right, round and back into the endpoint's right end.
          const r = (n) => Math.round(n * 100) / 100;
          groups.cables.append(svg('path', { class: 'cable dashed', d: `M${r(a.x)} ${r(a.y)} C${r(a.x + 320)} ${r(a.y)} ${r(end.x + 320)} ${r(end.y)} ${r(end.x)} ${r(end.y)}` }));
          // Its end dragged onto a device port binds the role there ("Play on …").
          const port = b.ports.find((q) => pin.outside.includes(q));
          this.hits.ends.push({ cable: { stack: stack.name, pin: pin.address, endpoint: b.endpoint, port, device: null, channel: null }, x: end.x, y: end.y, from: a });
        }
      }
    }
    this.model.cables.forEach((c, i) => {
      const a = pinAt.get(`${c.stack} out ${c.pin}`);
      const b = portAt.get(`${c.device} ${c.channel}`);
      if (!a || !b) return;
      this.hits.ends.push({ cable: c, x: b.x, y: b.y, from: a });
      const path = svg('path', { class: `cable${c.dashed ? ' dashed' : ''}`, d: cablePath(a, b, i) });
      path.append(svg('title', {}, `${c.pin} → ${c.port} (${c.endpoint}) → channel ${c.channel}`));
      groups.cables.append(path);
    });
    this.model.through.forEach((c, i) => {
      const a = captureAt.get(`${c.from.device} ${c.from.channel}`);
      const b = portAt.get(`${c.to.device} ${c.to.channel}`);
      if (!a || !b) return;
      // Its output end dragged moves or removes the connection (the capture slot stays).
      this.hits.ends.push({ through: c, x: b.x, y: b.y, from: a });
      const path = svg('path', { class: `cable${c.dashed ? ' dashed' : ''}`, d: cablePath(a, b, this.model.cables.length + i) });
      path.append(svg('title', {}, c.label));
      groups.cables.append(path);
    });
    if (this.layout.tray) {
      const t = this.layout.tray;
      groups.boxes.append(svg('rect', { class: 'tray', x: t.x, y: t.y, width: t.w, height: t.h, rx: 8 }));
      groups.boxes.append(svg('text', { class: 'box-kind', x: t.x + 24, y: t.y + 42 }, 'UNSTACKED'));
      this.model.unstacked.forEach((name, i) => groups.boxes.append(svg('text', { class: 'tray-text', x: t.x + 24, y: t.y + BOX_PU.title * PU + (i + 0.75) * TRAY_LINE_PU * PU }, fitText(name, capChars(TEXT.port, t.w - 48)))));
    }
    this.ghost = svg('path', { class: 'cable ghost', d: '' });
    this.cableSvg.replaceChildren(groups.cables);
    this.setupSvg.replaceChildren(groups.boxes, groups.pins, this.ghost);
  }

  // Setup-level cables, dragged (ADR 0051 §3, §9).

  /** What a press at plane point `p` grabs: a cable's device end (move), or a Stack's out pin (create); null for neither. */
  setupCableAt(p) {
    const reach = 18 / this.view.k;
    const near = (h) => Math.hypot(h.x - p.x, h.y - p.y) <= reach;
    const end = this.hits?.ends.find(near);
    if (end?.through) return { kind: 'through', cables: [end.through], from: end.from };
    if (end) return { kind: 'move', cable: end.cable, from: end.from };
    const inside = (h) => h.row && p.x >= h.row.x && p.x <= h.row.x + h.row.w && p.y >= h.row.y && p.y <= h.row.y + h.row.h;
    const capture = this.hits?.captures.find((h) => near(h) || inside(h));
    // An input jack with cables lifts them all (unplugged, or moved to another output); a free one starts a new one.
    const lifted = capture ? this.model.through.filter((t) => t.from.device === capture.box && capture.port.channels.includes(t.from.channel)) : [];
    if (lifted.length && near(capture)) return { kind: 'through', cables: lifted, from: { x: capture.x, y: capture.y } };
    if (capture) return { kind: 'capture', box: capture.box, port: capture.port, from: { x: capture.x, y: capture.y } };
    const hit = this.hits?.pins.find(near);
    if (!hit) return null;
    const siblings = (this.model.pins.get(hit.stack) ?? []).filter((q) => q.side === 'out' && q !== hit.pin && q.instrument === hit.pin.instrument);
    return { kind: 'create', pin: hit.pin, siblings, from: { x: hit.x, y: hit.y } };
  }

  /** The playback port under plane point `p` and the jack nearest it: `{box, port, channel, rect}`, or null. */
  setupPortAt(p) {
    const hit = this.hits?.ports.find((h) => p.x >= h.x && p.x <= h.x + h.w && p.y >= h.y && p.y <= h.y + h.h);
    if (!hit) return null;
    const jack = hit.jacks.reduce((best, j) => (!best || Math.abs(j.y - p.y) < Math.abs(best.y - p.y) ? j : best), null);
    return { box: hit.box, port: hit.port, channel: jack?.channel ?? hit.port.channels[0], rect: hit.rect };
  }

  /** The dragged cable drawn to plane point `p`, the port under it marked. */
  dragSetupCable(p) {
    const d = this.cableDrag;
    d.to = p;
    this.ghost?.setAttribute('d', cablePath(d.from, p));
    const target = this.setupPortAt(p);
    if (d.target?.rect !== target?.rect) {
      d.target?.rect?.classList.remove('target');
      target?.rect?.classList.add('target');
    }
    d.target = target;
  }

  /** The drag let go: what it writes (`cableDrop`), then written: the project's text by `patch`, the binding by `device.route`. */
  async dropSetupCable(event) {
    const d = this.cableDrag;
    this.cableDrag = null;
    d.target?.rect?.classList.remove('target');
    this.ghost?.setAttribute('d', '');
    if (!d.moved) return;
    const drop = d.target ? { box: d.target.box, port: d.target.port, channel: d.target.channel } : null;
    const instances = (this.graph?.top?.instances ?? []).map((i) => i.name);
    const result = cableDrop(d, drop, { bindings: this.model.bindings, instances, main: this.model.main, devices: this.devices, scope: event.shiftKey ? 'project' : 'machine' });
    if (!result.ops.length && !result.route && !result.routes?.length) {
      if (result.note) this.say(result.note);
      return;
    }
    try {
      await this.writeSetupCable(result);
      if (result.note) this.say(result.note);
    } catch (error) {
      this.say(error?.message ?? String(error));
    }
  }

  /**
   * Writes a cable: its project text (one patch of project.toml), then its
   * binding. A new output needs the run to start again (ADR 0038 v1: a run
   * keeps the outputs it started with): refused while playing, it is
   * written stopped and played again.
   */
  async writeSetupCable({ ops, route, routes }) {
    // ADR 0049: of the opening the graph shown is of.
    const patch = () => this.request(named({ type: 'patch', level: '', base: this.graph?.files?.[''] ?? null, ops }, graphGeneration(this.graph)));
    let restart = false;
    try {
      if (ops.length) {
        try {
          await patch();
        } catch (error) {
          if (!/(outputs|inputs) must stay/.test(error?.message ?? '')) throw error;
          await this.request({ type: 'transport.stop' });
          restart = true;
          await patch();
        }
      }
      for (const one of routes ?? (route ? [route] : [])) {
        await this.request(one).catch((error) => {
          // Refused: what the Setup holds now is read again (a saved one comes as the `setup` push).
          this.readSetup();
          throw error;
        });
      }
    } finally {
      if (restart) await this.request({ type: 'transport.play' }).catch((error) => this.say(error?.message ?? String(error)));
    }
  }

  /** The list of other devices (plane units): its head ("Other devices (N)", a click or Enter toggles it), and, expanded, a small box per device. */
  drawOthers(r) {
    const others = this.model.others;
    const g = svg('g', { 'data-others': '' });
    g.append(svg('rect', { class: 'others', x: r.x, y: r.y, width: r.w, height: r.h, rx: 10 }));
    const head = svg('g', { class: 'others-head', tabindex: 0, role: 'button', 'aria-expanded': String(this.othersOpen), 'data-others-toggle': '' });
    head.append(svg('rect', { x: r.x, y: r.y, width: r.w, height: OTHERS_PU.head * PU, rx: 10 }));
    head.append(svg('text', { class: 'box-title', x: r.x + 24, y: r.y + 52 }, `${this.othersOpen ? '▾' : '▸'} Other devices (${others.length})`));
    head.append(svg('title', {}, `${this.othersOpen ? 'Collapse' : 'Expand'} the devices nothing in this project uses: ${others.map((b) => b.name).join(', ')}`));
    head.addEventListener('click', () => this.toggleOthers());
    g.append(head);
    othersBoxes({ count: others.length, expanded: this.othersOpen }).forEach((s, i) => {
      const b = others[i];
      const x = r.x + s.x;
      const y = r.y + s.y;
      const box = svg('g', { 'data-device': b.key });
      box.append(svg('rect', { class: 'small', x, y, width: s.w, height: s.h, rx: 6 }));
      const name = svg('text', { class: 'small-name', x: x + 20, y: y + 46 }, fitText(b.name, capChars(TEXT.small, s.w - 40)));
      name.append(svg('title', {}, b.name));
      box.append(name, svg('text', { class: 'small-kind', x: x + 20, y: y + 82 }, channelSummary(b)));
      g.append(box);
      // A device that captures starts a cable from its row: its first input (ADR 0038 §7).
      if (b.present && b.outputs.length) this.hits.captures.push({ box: b.key, port: b.outputs[0], x: x + s.w, y: y + s.h / 2, row: { x, y, w: s.w, h: s.h } });
    });
    return g;
  }

  /** The list of other devices expanded or collapsed, kept per viewer (try/catch: storage may be refused). */
  toggleOthers() {
    this.othersOpen = !this.othersOpen;
    try {
      globalThis.localStorage?.setItem(OTHERS_KEY, this.othersOpen ? 'open' : 'closed');
    } catch {
      // Not kept: this page's view only.
    }
    this.relayout();
    this.shadowRoot?.querySelector?.('[data-others-toggle]')?.focus?.();
  }
}
