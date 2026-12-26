// The schematic’s drawing: each level a group, its wires, boxes, controls and faces built again by key.
// A part of <signal-schematic>’s class (ui/controls/schematic.js `withParts`): `this` is the schematic.

import { wireKey } from '../../lib/schematic-trace.js';
import { addPinAt, HEADER, PARAMS } from '../../lib/schematic-layout.js';
import { pinKey, sceneTones } from '../../lib/board-tone.js';
import { orthGeometry } from '../../lib/board-route.js';
import { cornerAt } from '../../lib/board-view.js';
import { unmatchedReason, voicesBadge } from '../../lib/slot.js';
import { drawOrder } from '../../lib/schematic-open.js';
import { scene } from '../../lib/schematic-scene.js';
import { bake, bakedMatrix, bakedPath, bakedPin, bakedPoint, bakedRect, bakeHolds, headPath, inBounds, reconcile, sameItems } from '../../lib/schematic-draw.js';
import { mutedOf } from '../../lib/schematic-levels.js';
import { matrix } from '../../lib/schematic-view.js';
import { READ_PX } from '../../lib/schematic-labels.js';
import { bundleWires, fanOf } from '../../lib/schematic-bundle.js';
import { collapsedAt, groupAnchors } from '../../lib/schematic-groups.js';
import { CONTROL_HEAD, controlFraction, controlValue, controlValueText, fitText, glyphParts } from '../../lib/schematic-controls.js';
import { FACE_LABEL_CHARS } from '../../lib/schematic-face.js';
import { el } from './shared.js';

/** A module's card radius (layout units), the Deck's Wiring boxes' (ui/controls/plane.js `.w-box`). */
const CARD_RX = 6;

/** Text smaller than this on screen (px) is not drawn (READ_PX: every text of the drawing scales with it, 2026-10-20). */
const MIN_TEXT_PX = READ_PX;

/** After the view settles (ms), the level streams follow it. */
const SETTLE_MS = 150;

/** An open composite's own pins are at most this radius on screen (px). */
const OPEN_PIN_PX = 4;

export class DrawPart {
  render() {
    if (!this.graph || this.viewport.w === 0) return;
    this.renderCount = (this.renderCount ?? 0) + 1;
    if (!this.fitted) {
      this.view = this.fitAll();
      this.fitted = true;
    }
    const layoutOf = (level) => this.layoutOf(level);
    // Only what the person zoomed into is open (`pinned`; ADR 0047 §8: its die drawn in its package, nothing moved).
    this.drawn = scene({ layoutOf, view: this.view, viewport: this.viewport, pinned: this.pinned });
    // Zoomed out past a die's threshold (ADR 0047 §8): its level is left, as Escape leaves it.
    if (this.leaveFaded()) this.drawn = scene({ layoutOf, view: this.view, viewport: this.viewport, pinned: this.pinned });
    // Zoomed in over one (2026-10-31, semantic zoom): it opens, fading in from where zooming out leaves it.
    this.openRisen();
    this.applyRise();
    // ADR 0047 phase 4: one colour per net, carried into each die through its package's pins.
    sceneTones(this.drawn.levels);
    // Kept in the coordinates of the deepest level under the centre.
    this.view = this.drawn.view;
    this.open = this.drawn.open;
    // A level with nothing on screen is not drawn, nor a parent of which
    // only open boxes' insides show (the background's colour).
    // An open composite's inside is drawn even with nothing of it on screen: the links across its edge lead into it (2026-10-20).
    const shown = this.drawn.levels.filter((level) => (level.nodes.length || level.wires.length || level.parent) && !level.behind);
    let changed = false;
    const paths = [];
    for (const level of shown) {
      const drew = this.drawLevel(level);
      if (drew === null) continue;
      paths.push(level.path);
      changed = drew || changed;
    }
    for (const path of this.groups.keys()) {
      if (!paths.includes(path)) {
        this.groups.delete(path);
        changed = true;
      }
    }
    // Only when levels open or close: a pan or a zoom changes matrices.
    if (!sameItems(paths, this.order)) {
      this.svg.replaceChildren(...paths.map((path) => this.groups.get(path).g));
      this.order = paths;
    }
    if (changed) this.collectBars();
    this.applyDepth();
    this.applyMarks();
    this.applyTrace();
    this.applyDrag();
    this.faces?.sync(this.drawn);
    this.board?.showMeasures(this.layoutOf(''));
    this.drawCrumbs();
    // A selected composite opened or closed (a click, its ×, the sidebar's
    // own Open in place or Close): its buttons follow.
    if (this.sideStateKey() !== this.sideShownKey) this.showSide();
    this.applyBars();
    clearTimeout(this.levelTimer);
    this.levelTimer = setTimeout(() => this.updateLevels(), SETTLE_MS);
  }

  /**
   * Level `level` (a scene entry) in its group: its matrix always, its
   * elements only when what it shows changed. Returns whether they did, or
   * null for a level its coordinates cannot place on screen (past the
   * camera's precision), which is not drawn: never a matrix out of bounds.
   */
  drawLevel(level) {
    let drawn = this.groups.get(level.path);
    if (!drawn) {
      const wires = el('g');
      const overlay = el('g', { class: 'overlay' });
      const nodes = el('g');
      // An open composite's edge crossed (its box's pins to its frame's), and the level's labels in its own units (2026-10-20).
      const links = el('g');
      const labels = el('g', { class: 'labels' });
      // A slot's inside opened: the slot's face at its top (2026-10-30), its area drawn here.
      const face = el('g');
      // ADR 0047 §5–6: the plate's area under the board, its cards' ghosts over it (X-ray), the nets drawn as labels.
      const plate = el('g', { class: 'plate-layer' });
      const ghosts = el('g', { class: 'plate-layer plate-ghosts' });
      const nets = el('g', { class: 'net-labels' });
      // ADR 0047 phase 4: the ribbons' bands, under the wires (each member drawn over its band, its way through it visible).
      const ribbons = el('g', { class: 'ribbons' });
      drawn = { g: el('g'), plate, ghosts, ribbons, wires, links, overlay, face, nodes, labels, nets, baked: null, wireCache: new Map(), nodeCache: new Map(), bundleCache: new Map(), shown: null, labelKey: null, sizes: [] };
      drawn.g.append(plate, ribbons, wires, links, overlay, drawn.face, nodes, ghosts, labels, nets);
      this.groups.set(level.path, drawn);
    }
    const transform = level.transform;
    if (!drawn.baked || drawn.layout !== level.layout || !bakeHolds(drawn.baked, transform, this.viewport)) {
      if (drawn.layout !== level.layout) drawn.bundleCache = new Map();
      drawn.baked = bake(transform, this.viewport);
      drawn.layout = level.layout;
      drawn.wireCache = new Map();
      drawn.nodeCache = new Map();
      drawn.shown = null;
    }
    const placed = bakedMatrix(drawn.baked, transform);
    if (!drawn.baked.representable || !inBounds(placed)) return null;
    const text = (px) => px * transform.k >= MIN_TEXT_PX;
    const open = level.nodes.filter((n) => n.composite && this.drawn.open.has(`${level.path}/${n.name}`)).map((n) => n.name).join('/');
    // An open composite's own pins keep about their size on screen (in half-octave steps of the scale): never huge discs over its frame.
    level.pinK = open ? 2 ** (Math.floor(Math.log2(transform.k) * 2) / 2) : 1;
    level.openKey = open;
    // The box around this level's inside, when it is open in place: its pins are joined to the frame's (its groups collapsed or not).
    const parentCollapsed = Boolean(level.parent?.collapsed);
    // ADR 0047 phase 4: a board's corners are rounded to CORNER_PX on screen (in half-octave steps of the scale), its tones its nets'.
    level.corner = level.layout.board ? cornerAt(transform.k) : null;
    const sizes = `${text(12)} ${text(9)}${open ? ` ${level.pinK}` : ''} ${parentCollapsed} ${this.board?.key ?? ''} ${level.corner ?? ''} ${level.toneKey ?? ''}`;
    // M2.13-2: a pair's wires bundled at small scale (ui/lib/schematic-bundle.js), the traced and selected ones on their own above.
    const solo = this.soloWires(level);
    // A level a box of which is dragged: every wire on its own, as DragFollow moves them by id.
    const dragging = this.levelDragged(level);
    // On the board (ADR 0047, the owner's verdict) zoom decides nothing drawn: every wire on its own, every pin.
    const steady = Boolean(level.layout.board);
    const fan = dragging || steady ? 1 : fanOf(transform.k);
    // Small, a composite's port groups are one pin each, its wires joining it (not while a box of the level is dragged).
    const collapsed = !dragging && !steady && collapsedAt(transform.k);
    level.collapsed = collapsed;
    const soloKey = [...solo].join('\t');
    // ADR 0047 §6: a hidden kind's wires are not drawn; a labelled net traced or selected is drawn whole.
    const levelWires = this.board?.wires(level, solo, (w) => wireKey(w.written)) ?? level.wires;
    const shown = drawn.shown;
    const same =
      shown &&
      shown.sizes === sizes &&
      shown.open === open &&
      shown.fan === fan &&
      shown.collapsed === collapsed &&
      shown.solo === soloKey &&
      shown.metered === this.metered &&
      shown.mutedKey === this.mutedKey &&
      sameItems(shown.nodes, level.nodes) &&
      sameItems(shown.wires, levelWires);
    if (same) level.bundles = shown.items;
    else {
      const baked = drawn.baked;
      const ends = collapsed ? this.groupEnds(level.layout) : null;
      const items = bundleWires(levelWires, transform.k, { solo, bottom: level.layout.bottom, cache: drawn.bundleCache, fanned: dragging || steady, ends, avoid: level.layout.avoid ?? null });
      level.bundles = items;
      const wires = reconcile(
        drawn.wireCache,
        items,
        (w) => (w.kind === 'bundle' ? `bundle ${w.key}` : w.id),
        () => '',
        (w) => (w.kind === 'bundle' ? this.bundleElement(level, w, baked) : this.wireElement(level, w, baked)),
      );
      // An open composite's frame last, over the neighbours it grew over (M2.13-3; hit testing takes it there first).
      const nodes = reconcile(
        drawn.nodeCache,
        drawOrder(level.nodes, level.layout.opened),
        (n) => n.id,
        (n) => {
          const address = `${level.path}/${n.name}`;
          return `${this.drawn.open.has(address)} ${sizes} ${collapsed} ${this.metered === address} ${mutedOf(this.mutedSet, address)}`;
        },
        (n) => this.nodeElement(level, n, baked, text, collapsed),
      );
      if (!sameItems([...drawn.wires.children], wires.elements)) drawn.wires.replaceChildren(...wires.elements);
      drawn.links.replaceChildren(...this.linkElements(level, baked));
      drawn.face.replaceChildren(...(level.layout.face ? [this.faceArea(baked, level.layout.face, `${level.path}#frame`, { path: level.path, root: level.path })] : []));
      if (level.layout.board && level.path === '') {
        this.board?.drawPlate(drawn.plate, drawn.ghosts, baked, bakedRect, bakedPoint, (...a) => this.faceArea(...a), text, level.layout);
        drawn.nets.replaceChildren();
        this.board?.drawRibbons(drawn.ribbons, drawn.nets, level, baked, bakedRect, bakedPoint, text);
      } else {
        drawn.plate.replaceChildren();
        drawn.ghosts.replaceChildren();
        // A die's own net labels, and the stubs at its edge pins naming what enters and leaves there (ADR 0047 §8).
        if (level.layout.board) {
          drawn.nets.replaceChildren();
          this.board?.drawRibbons(drawn.ribbons, drawn.nets, level, baked, bakedRect, bakedPoint, text);
        } else {
          drawn.nets.replaceChildren();
          drawn.ribbons.replaceChildren();
        }
      }
      if (!sameItems([...drawn.nodes.children], nodes.elements)) drawn.nodes.replaceChildren(...nodes.elements);
      drawn.wireCache = wires.cache;
      drawn.nodeCache = nodes.cache;
      drawn.shown = { sizes, open, fan, collapsed, solo: soloKey, metered: this.metered, mutedKey: this.mutedKey, items, nodes: level.nodes, wires: levelWires };
    }
    drawn.placed = placed;
    drawn.g.setAttribute('transform', matrix(placed));
    // Around an open composite's frame the level is dimmed (M2.13-3): its other boxes and wires, not the frame or the wires crossing into it.
    const surround = Boolean(level.layout.opened);
    if (drawn.surround !== surround) {
      drawn.surround = surround;
      drawn.g.setAttribute('class', surround ? 'surround' : '');
    }
    return !same;
  }

  /** The class of `wire`'s tone at `level` (ADR 0047 phase 4): its net's colour, a die's interface wire its package pin's. */
  toneClass(level, wire) {
    const tone = level.tones?.get(wire.id) ?? (wire.kind === 'binding' ? 'binding' : wire.shape);
    return tone === 'binding' && wire.kind !== 'binding' ? 'tone-leg' : tone;
  }

  /** `wire`'s geometry at `level`: a board's with its corners rounded to CORNER_PX on screen (`level.corner`). */
  wireShape(level, wire) {
    if (!wire.orth || !level.corner) return wire;
    // A wire drawn in a lane or a ribbon turns square: lanes a unit or three apart would cross each other's rounded turns.
    return orthGeometry(wire.display ?? wire.corners, wire.display ? 0 : level.corner);
  }

  wireElement(level, wire, baked) {
    const from = `${level.path}/${String(wire.written.from).replace(/^\//, '')}`;
    const shape = this.wireShape(level, wire);
    return el('path', {
      class: ['wire', this.toneClass(level, wire), wire.dashed ? 'dashed' : '', wire.crossing ? 'crossing' : '', wire.kind === 'binding' ? 'binding' : ''].filter(Boolean).join(' '),
      d: bakedPath(baked, shape.points, shape.curve),
      'data-address': from,
      'data-label': wire.label,
      'data-part': 'schematic',
    });
  }

  /** A bundle (M2.13-2): one thick path of its pair while folded, else its wires fanning out; its count is with the level's labels (drawLabels). */
  bundleElement(level, bundle, baked) {
    const shape = bundle.wires[0].shape;
    const group = el('g', { class: 'bundle', 'data-label': bundle.wires.map((w) => w.label).join('\n'), 'data-part': 'schematic' });
    if (!bundle.members.length) {
      const binding = bundle.wires.every((w) => w.kind === 'binding') ? ' binding' : '';
      const path = el('path', { class: `wire ${shape}${binding}`, d: bakedPath(baked, bundle.points, bundle.curve) });
      path.style.strokeWidth = `${1.5 + Math.log2(bundle.count)}px`;
      group.append(path);
    }
    for (const m of bundle.members) {
      const shape = m.wire.orth && level.corner ? this.wireShape(level, m.wire) : m;
      group.append(el('path', { class: ['wire', this.toneClass(level, m.wire), m.wire.dashed ? 'dashed' : '', m.wire.kind === 'binding' ? 'binding' : ''].join(' ').trim(), d: bakedPath(baked, shape.points, shape.curve) }));
    }
    return group;
  }

  /** Whether a box of `level` (a scene entry) is being dragged: its wires each on their own, its groups open. */
  levelDragged(level) {
    return Boolean(this.gesture?.follow && this.gesture.moved && this.gesture.hit.level === level.level);
  }

  /**
   * The ends of `layout`'s wires to and from a collapsed port group (M2.13-2,
   * ui/lib/schematic-groups.js): its pin, and the group's key, for
   * `bundleWires`; null for a wire with neither end in a group of several.
   */
  groupEnds(layout) {
    let ends = this.groupEndsOf?.get(layout);
    if (ends) return ends;
    const anchors = new Map(layout.nodes.filter((n) => n.groups).map((n) => [n.id, groupAnchors(n)]));
    ends = (w) => {
      const a = anchors.get(w.from.node)?.get(w.from.port);
      const b = anchors.get(w.to.node)?.get(w.to.port);
      if (!a && !b) return null;
      return { a: a ? { x: a.x, y: a.y } : (w.ends?.a ?? w.curve.start), b: b ? { x: b.x, y: b.y } : (w.ends?.b ?? w.curve.segs.at(-1).to), key: `${a?.group.key ?? ''}|${b?.group.key ?? ''}` };
    };
    this.groupEndsOf ??= new WeakMap();
    this.groupEndsOf.set(layout, ends);
    return ends;
  }

  /**
   * The `wireKey`s of `level`'s wires drawn on their own over their
   * bundles: the selected, the traced, and those crossing into an open
   * composite's frame (M2.13-3: each continues to its own pin, never
   * folded into a bundle at the edge).
   */
  soloWires(level) {
    const path = level.path;
    const solo = new Set(this.tracing?.result?.wires.get(path) ?? []);
    for (const s of this.selected) if (s.kind === 'wire' && s.path === path) solo.add(wireKey(s.wire.written));
    if (level.layout.opened) for (const w of level.layout.wires) if (w.crossing) solo.add(wireKey(w.written));
    return solo;
  }

  /**
   * A panel control's node (ui/lib/schematic-controls.js): a compact box
   * tinted apart from the modules', its label, its type's glyph and its
   * value (both written again in place as the value changes,
   * `updateControls`), an input pin per address at its left and, for a
   * control that writes, an output pin per address at its right.
   */
  controlElement(level, node, baked, text) {
    if (node.via) return this.viaElement(level, node, baked, text);
    const m = baked.m;
    const writer = node.outs.length > 0;
    const group = el('g', { class: `node control ${writer ? 'writer' : 'reader'} ${node.type}${node.via ? ' via' : ''}` });
    group.dataset.address = node.binds[0]?.address ?? '';
    group.dataset.label = node.name;
    group.dataset.part = 'schematic';
    group.dataset.control = node.id;
    const box = bakedRect(baked, node);
    if (box) group.append(el('rect', { class: 'box', rx: 7 * m, ...box }));
    // The band its label sits in, the type's tint.
    const band = bakedRect(baked, { x: node.x, y: node.y, w: node.w, h: CONTROL_HEAD });
    if (band) group.append(el('rect', { class: 'band', rx: 7 * m, ...band }));
    const write = (p, size, attributes, content) => {
      const at = bakedPoint(baked, p);
      const t = el('text', { ...attributes, x: at.x, y: at.y, 'font-size': size * m }, content);
      group.append(t);
      return t;
    };
    const several = Math.max(node.ins.length, node.outs.length) > 1;
    if (text(9)) write({ x: node.x + node.w / 2, y: node.y + 10 }, 9, { class: 'control-label', 'text-anchor': 'middle' }, fitText(node.name, Math.floor((node.w - 6) / 5)));
    const glyph = el('g', { class: 'glyph' });
    group.append(glyph);
    const value = text(8) ? write({ x: node.x + node.w / 2, y: node.y + node.h - 4 }, 8, { class: 'control-value', 'text-anchor': 'middle' }, '') : null;
    // With several pins a side, each is named inside the box; the glyph moves out of their way to the middle.
    const area = several ? { x: node.x + node.w / 2 - 8, y: node.y + CONTROL_HEAD + 2, w: 16, h: node.h - CONTROL_HEAD - 14 } : { x: node.x + 10, y: node.y + CONTROL_HEAD + 2, w: node.w - 20, h: node.h - CONTROL_HEAD - 14 };
    this.controlTexts.set(node.id, { node, value, glyph, baked, area, fraction: undefined, text: undefined, built: this.renderCount });
    for (const pin of [...node.ins, ...node.outs]) {
      const out = pin.direction === 'out';
      const kind = ['pin', pin.shape, 'control-pin', pin.connected ? 'connected' : '', pin.role ? '' : 'unmatched'].filter(Boolean).join(' ');
      const tip = `${pin.address}${out ? ' (sets it)' : writer ? ' (what else drives it)' : ' (reads it)'}${pin.role ? '' : ': not wired here (inside a composite)'}`;
      const data = { class: kind, 'data-address': pin.address, 'data-direction': pin.direction, 'data-label': tip, 'data-part': 'schematic' };
      const shape = bakedPin(baked, level.transform, this.viewport, pin, 3);
      if (shape.circle) group.append(el('circle', { ...data, ...shape.circle }));
      else if (shape.polygon.length) group.append(el('polygon', { ...data, points: shape.polygon.map((p) => `${p.x},${p.y}`).join(' ') }));
      if (several && text(7)) write({ x: pin.x + (out ? -4 : 4), y: pin.y + 2.5 }, 7, { class: 'pin-label', 'text-anchor': out ? 'end' : 'start' }, fitText(pin.label, 6));
    }
    this.updateControl(node.id);
    return group;
  }

  /**
   * A via (ADR 0047 §5): a plate control on the board, a small pad at its
   * place under the live control, its pins on its sides and its name small
   * above it. The control itself is the plate's (Plate and X-ray layers).
   */
  viaElement(level, node, baked, text) {
    const m = baked.m;
    const writer = node.outs.length > 0;
    const group = el('g', { class: `node control via ${writer ? 'writer' : 'reader'} ${node.type}` });
    group.dataset.address = node.binds[0]?.address ?? '';
    group.dataset.label = node.name;
    group.dataset.part = 'schematic';
    group.dataset.control = node.id;
    const box = bakedRect(baked, node);
    if (box) group.append(el('rect', { class: 'box', rx: 3 * m, ...box }));
    if (text(7)) {
      const at = bakedPoint(baked, { x: node.x + node.w / 2, y: node.y - 2 });
      group.append(el('text', { class: 'via-label', x: at.x, y: at.y, 'font-size': 6 * m, 'text-anchor': 'middle' }, fitText(node.name, 14)));
    }
    for (const pin of [...node.ins, ...node.outs]) {
      const out = pin.direction === 'out';
      // ADR 0047 phase 4: in its leg's tone.
      const tone = level.pinTones?.get(pinKey(node.id, out, pin.name));
      const kind = ['pin', tone === 'binding' ? 'tone-leg' : (tone ?? pin.shape), 'control-pin', pin.connected ? 'connected' : '', pin.role ? '' : 'unmatched'].filter(Boolean).join(' ');
      const data = { class: kind, 'data-address': pin.address, 'data-direction': pin.direction, 'data-label': `${pin.address}${out ? ' (sets it)' : ' (reads it)'}`, 'data-part': 'schematic' };
      const shape = bakedPin(baked, level.transform, this.viewport, pin, 2);
      if (shape.circle) group.append(el('circle', { ...data, ...shape.circle }));
      else if (shape.polygon.length) group.append(el('polygon', { ...data, points: shape.polygon.map((p) => `${p.x},${p.y}`).join(' ') }));
    }
    return group;
  }

  /** Control `id`'s value and glyph, written again only when they changed. */
  updateControl(id) {
    const shown = this.controlTexts.get(id);
    if (!shown) return;
    const now = controlValue(shown.node, this.connection?.description, this.cardValues);
    const fraction = controlFraction(shown.node, now);
    // A control of no parameter (a meter, a scope, a button of an input) names what it binds; a value not known yet is a dash.
    const text = now ? controlValueText(now) || '—' : shown.node.outs.length && shown.node.binds.some((b) => b.role === 'parameter') ? '—' : (shown.node.binds[0]?.name ?? '');
    if (shown.value && text !== shown.text) shown.value.textContent = fitText(text, Math.floor((shown.node.w - 4) / 4.4));
    shown.text = text;
    // The glyph's mark moves by whole percent.
    const step = Number.isFinite(fraction) ? Math.round(fraction * 100) : NaN;
    if (Object.is(step, shown.fraction)) return;
    shown.fraction = step;
    const parts = [];
    for (const part of glyphParts(shown.node.type, shown.area, fraction)) {
      const { class: kind, ...a } = part.attributes;
      if (part.tag === 'rect') {
        const r = bakedRect(shown.baked, { x: a.x, y: a.y, w: a.w, h: a.h });
        if (r) parts.push(el('rect', { class: kind, ...r, rx: (a.rx ?? 0) * shown.baked.m }));
      } else if (part.tag === 'circle') {
        const c = bakedPoint(shown.baked, { x: a.cx, y: a.cy });
        parts.push(el('circle', { class: kind, cx: c.x, cy: c.y, r: a.r * shown.baked.m }));
      } else if (part.tag === 'line') {
        const p = bakedPoint(shown.baked, { x: a.x1, y: a.y1 });
        const q = bakedPoint(shown.baked, { x: a.x2, y: a.y2 });
        parts.push(el('line', { class: kind, x1: p.x, y1: p.y, x2: q.x, y2: q.y }));
      } else if (part.tag === 'path') {
        parts.push(el('path', { class: kind, d: bakedPath(shown.baked, a.points) }));
      }
    }
    shown.glyph.replaceChildren(...parts);
  }

  /** Every drawn control's value (a `describe`, a stream frame). */
  updateControls() {
    for (const [id, shown] of this.controlTexts) {
      // A control no longer drawn (its level built again without it) is let go.
      if (!shown.glyph.isConnected && shown.built !== this.renderCount) this.controlTexts.delete(id);
      else this.updateControl(id);
    }
  }

  nodeElement(level, node, baked, text, collapsed = false) {
    if (node.kind === 'control') return this.controlElement(level, node, baked, text);
    const m = baked.m;
    const address = `${level.path}/${node.name}`;
    const isOpen = this.drawn.open.has(address);
    const muted = node.kind === 'instance' ? mutedOf(this.mutedSet, address) : null;
    const slotted = node.kind === 'instance' ? node.slot : null;
    const classes = ['node', node.kind === 'instance' ? '' : 'pins', node.edge ? 'edge' : '', node.composite ? 'composite' : '', isOpen ? 'open' : '', muted ? 'muted' : '', slotted ? 'slot' : '', slotted && !slotted.load ? 'empty' : ''];
    const group = el('g', { class: classes.join(' ').replace(/\s+/g, ' ').trim() });
    if (node.kind === 'instance') {
      group.dataset.address = address;
      group.dataset.label = node.name;
      group.dataset.part = 'schematic';
    }
    const rect = (r, attributes) => {
      const at = bakedRect(baked, r);
      if (at) group.append(el('rect', { ...attributes, ...at }));
    };
    const label = (p, size, attributes, content) => {
      const at = bakedPoint(baked, p);
      group.append(el('text', { ...attributes, x: at.x, y: at.y, 'font-size': size * m }, content));
    };
    // ADR 0047 §7 (phase 4): a chip is a package, a body with its pins as short legs on its edges; nothing else on it
    // looks like a pin (the notch at its top, read as one, is gone).
    rect(node, { class: 'box', rx: CARD_RX * m });
    // A card (the Deck's Wiring boxes' look, 2026-11-02): a header band with its name and module, within HEADER (no layout changes).
    if (node.kind === 'instance') {
      const at = bakedRect(baked, { x: node.x, y: node.y, w: node.w, h: HEADER - 4 });
      // Inset by half the box's 1.5 px edge, so the band never covers it.
      const inset = at && { x: at.x + 0.75, y: at.y + 0.75, width: at.width - 1.5, height: at.height - 0.75 };
      if (inset && inset.width > 0 && inset.height > 0) group.append(el('path', { class: 'head', d: headPath(inset, Math.max(0, CARD_RX * m - 0.75), at.y !== bakedPoint(baked, node).y) }));
    }
    // 2026-10-30: a closed slot's face, its part as on the panel, over this area (ui/controls/schematic-faces.js).
    if (node.face && !isOpen && node.kind === 'instance') {
      const f = node.face;
      group.append(this.faceArea(baked, { ...f, x: node.x + f.dx, y: node.y + f.dy }, address, { path: level.path, slot: node.name, root: address, base: slotted?.part?.base ?? '' }));
    }
    if (node.composite) rect({ x: node.x + 3, y: node.y + 3, w: node.w - 6, h: node.h - 6 }, { class: 'frame', rx: 3 * m });
    // ADR 0047 phase 5: a die's connector on its package's top edge (its parameters' pins in one group, the ribbon from the plate
    // entering there), outlined and labelled with its count; on the die's own strip, the same outline.
    const connector = node.connector ? { x0: node.x + node.connector.dx0, x1: node.x + node.connector.dx1, label: node.connector.label } : node.id === PARAMS && node.connector ? { x0: node.connector.x0, x1: node.connector.x1, label: null } : null;
    if (connector) {
      const r = node.kind === 'instance' ? 3 : 6;
      rect({ x: connector.x0, y: node.y - r, w: connector.x1 - connector.x0, h: 2 * r }, { class: 'connector', rx: r * m });
      // Its label beside it, just above the edge (inside, it would lie on the chip's title).
      if (connector.label && text(7)) label({ x: connector.x1 + 3, y: node.y - 3 }, 6, { class: 'connector-label', 'text-anchor': 'start' }, connector.label);
    }
    if (text(12) && node.kind === 'instance') {
      label({ x: node.x + 8, y: node.y + 14 }, 12, { class: 'name' }, `${node.name}${voicesBadge(slotted)}`);
      label({ x: node.x + 8, y: node.y + 26 }, 9.5, { class: slotted ? 'module slot-content' : 'module' }, node.subtitle ?? node.module);
    }
    // ADR 0037 §7: a slot's "+" pins add an input or an output to its interface (shown in Edit patch only, by the CSS).
    if (slotted && !isOpen && text(9)) {
      for (const side of ['in', 'out']) {
        const at = addPinAt(node, side);
        const p = bakedPoint(baked, { x: at.x + (side === 'out' ? -8 : 8), y: at.y + 3 });
        const plus = el('text', { class: 'add-pin', x: p.x, y: p.y, 'font-size': 11 * m, 'text-anchor': 'middle', 'data-add-pin': side, 'data-address': address }, '+');
        plus.append(el('title', {}, side === 'out' ? `Add an output to ${node.name}` : `Add an input to ${node.name}`));
        group.append(plus);
      }
    }
    if (muted && text(9)) label({ x: node.x + node.w - 8, y: node.y + 14 }, 9, { class: 'muted-mark', 'text-anchor': 'end' }, muted === 'self' ? 'muted' : 'muted inside');
    const metered = node.kind === 'instance' && !isOpen && this.metered === address;
    const bars = [];
    // An open composite's pins drawn at OPEN_PIN_PX on screen at most (zoomed into its inside, they would grow over its frame).
    const radius = isOpen ? Math.min(3, OPEN_PIN_PX / (level.pinK ?? 1)) : 3;
    // A collapsed box (M2.13-2): one pin per group of several, at its middle.
    const anchors = collapsed && node.groups ? groupAnchors(node) : null;
    const grouped = new Set();
    for (const pin of [...node.ins, ...node.outs]) {
      const out = pin.direction === 'out';
      const anchor = anchors?.get(pin.name);
      if (anchor) {
        if (grouped.has(anchor.group)) continue;
        grouped.add(anchor.group);
        const g = anchor.group;
        const address = node.kind === 'instance' ? `${level.path}/${node.name}.${pin.name}` : `${level.path}.${pin.name}`;
        const shape = bakedPin(baked, level.transform, this.viewport, { ...pin, x: anchor.x, y: anchor.y }, radius);
        const prefix = node.kind === 'instance' ? `${level.path}/${node.name}.` : `${level.path}.`;
        const data = {
          class: `pin group ${pin.shape} connected`,
          'data-address': address,
          'data-members': g.pins.map((p) => `${prefix}${p.name}`).join(' '),
          'data-direction': pin.direction,
          'data-label': `${g.label} (${g.pins.length})`,
          'data-part': 'schematic',
        };
        if (shape.circle) group.append(el('circle', { ...data, ...shape.circle }));
        else if (shape.polygon.length) group.append(el('polygon', { ...data, points: shape.polygon.map((p) => `${p.x},${p.y}`).join(' ') }));
        continue;
      }
      const portAddress = node.kind === 'instance' ? `${address}.${pin.name}` : `${level.path}.${pin.name}`;
      // ADR 0037 §7: an unmatched slot port's pin is hollow, the reason in its tooltip.
      const reason = slotted ? unmatchedReason(slotted, pin.name) : null;
      // ADR 0037, editable insides: a slot inside's frame pin not wired inside yet is hollow too.
      const loose = node.kind !== 'instance' && pin.unmatched;
      // ADR 0047 phase 4: a pin in its net's tone (a parameter a knob's leg sets amber, outside and inside its die alike).
      const tone = level.pinTones?.get(pinKey(node.id, out, pin.name));
      const toneClass = tone === 'binding' ? 'tone-leg' : (tone ?? pin.shape);
      const kind = ['pin', toneClass, pin.parameter ? 'parameter' : '', pin.connected ? 'connected' : '', reason || loose ? 'unmatched' : '', this.board?.hiddenKind(pin.shape) ? 'kind-hidden' : ''].filter(Boolean).join(' ');
      // ADR 0047 §7: a package's leg, outside its edge.
      // A top pin's leg stands up from the chip's top edge (ADR 0047 §7), its name in its tooltip.
      if (node.kind === 'instance' && !isOpen && !anchors && text(9)) rect(pin.side === 'top' ? { x: pin.x - 1.5, y: pin.y - 5, w: 3, h: 5 } : { x: out ? pin.x : pin.x - 5, y: pin.y - 1.5, w: 5, h: 3 }, { class: 'leg' });
      // Not `label`: that is the drawing helper above, which the pin labels below call.
      const tip = reason ? `${pin.name}: unmatched, ${reason}` : loose ? `${pin.name}: not wired inside yet` : pin.name;
      const data = { class: kind, 'data-address': portAddress, 'data-direction': pin.direction, 'data-label': tip, 'data-part': 'schematic' };
      const shape = bakedPin(baked, level.transform, this.viewport, pin, radius);
      if (shape.circle) group.append(el('circle', { ...data, ...shape.circle }));
      else if (shape.polygon.length) group.append(el('polygon', { ...data, points: shape.polygon.map((p) => `${p.x},${p.y}`).join(' ') }));
      // A composite's and a frame's pins are labelled by the level's labels (drawLabels), in its units as well.
      if (text(9) && !isOpen && !node.composite && node.kind === 'instance' && pin.side !== 'top') {
        // Beside a face, cut to its column (its whole name in its tooltip).
        label({ x: pin.x + (out ? -6 : 6), y: pin.y + 3.5 }, 10, { class: 'pin-label', 'text-anchor': out ? 'end' : 'start' }, node.face ? fitText(pin.name, FACE_LABEL_CHARS) : pin.name);
      }
      if (metered && pin.shape === 'signal') {
        // Fixed size whatever its state: only the fill's place and width change. An input's inside its box at the left, an output's at the right.
        const bar = el('g', { class: 'meter', 'data-state': 'idle' });
        const x = out ? pin.x - 34 : pin.x + 6;
        const y = pin.y + 5;
        const track = bakedRect(baked, { x, y, w: 28, h: 3 });
        if (track) bar.append(el('rect', { class: 'level', ...track }));
        const at = bakedPoint(baked, { x, y });
        const fill = el('rect', { class: 'level-fill', x: at.x, y: at.y, width: 0, height: 3 * m });
        bar.append(fill);
        const mark = bakedRect(baked, { x, y: y + 1, w: 28, h: 1 });
        if (mark) bar.append(el('rect', { class: 'level-mark', ...mark }));
        group.append(bar);
        bars.push([portAddress, { bar, fill, x: at.x, width: 28 * m }]);
      }
    }
    this.barsOf.set(group, bars);
    return group;
  }

  /**
   * The area of a slot's face (`face`: its rectangle in the level's units,
   * its `file`, `error`), id `id`: a tinted rectangle (what shows where the
   * face is too small to draw) and its corners, unclipped, for the face
   * placed over it (`SchematicFaces.sync`, by the group's screen matrix, so
   * it follows the view, a drag and an open frame alike).
   */
  faceArea(baked, face, id, { path, slot = '', root, base = '' }) {
    const group = el('g', { class: 'face-area' });
    const a = bakedPoint(baked, { x: face.x, y: face.y });
    const b = bakedPoint(baked, { x: face.x + face.w, y: face.y + face.h });
    Object.assign(group.dataset, { face: id, file: face.file, path, slot, root, base, error: face.error ?? '', x0: a.x, y0: a.y, x1: b.x, y1: b.y, nw: face.natural?.w ?? '' });
    const at = bakedRect(baked, face);
    if (at) group.append(el('rect', { class: 'face-back', rx: 6 * baked.m, ...at }));
    return group;
  }
}
