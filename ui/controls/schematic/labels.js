// The pins’ labels, summaries and counts.
// A part of <signal-schematic>’s class (ui/controls/schematic.js `withParts`): `this` is the schematic.

import { parentPath } from '../../lib/schematic-trace.js';
import { HEADER } from '../../lib/schematic-layout.js';
import { ownedLabels } from '../../lib/schematic-drag.js';
import { boundaryLinks } from '../../lib/schematic-scene.js';
import { bakedPath, bakedPoint, bakedRect } from '../../lib/schematic-draw.js';
import { toLocal } from '../../lib/schematic-view.js';
import { COUNT_UNITS, frameSides, insideNote, LABEL_PX, labelOwners, levelCounts, levelLabels, outsideNote, pinText, PITCH_PX, READ_PX, setMeasure } from '../../lib/schematic-labels.js';
import { countPlaces, countsShown } from '../../lib/schematic-bundle.js';
import { exportFacts, groupAnchors, labelDetail, notesAt, portGroups } from '../../lib/schematic-groups.js';
import { el } from './shared.js';

/** An open composite's box's pin names are hidden above this text size on screen (px): zoomed into it, its frame inside names the same ports. */
const OUTWARD_MAX_PX = 40;

export class LabelsPart {
  /**
   * The label of a boundary pin (M2.13-2): its name; on a frame's pin
   * (`box` false) where it connects outside, always; on a closed
   * composite's (`box`) where it goes inside, when `inside` (the box
   * hovered) or traced; and a traced pin's trace summary after its note,
   * never instead of it.
   */
  pinLabel(box, address, name, inside) {
    const side = box ? 'inside' : 'outside';
    const traced = Boolean(this.tracing?.result?.pins.has(address));
    let note = null;
    if (!box || inside || traced) {
      const key = `${side} ${address}`;
      if (!this.notes.has(key)) this.notes.set(key, (box ? insideNote : outsideNote)(this.graph, address, this.noteResolver));
      note = this.notes.get(key);
    }
    return pinText(name, note, traced ? this.badgeFor(address, side) : null);
  }

  /**
   * The port labels of the closed composites' boxes and of the frames, the
   * boxes' summaries and the bundles' counts (M2.13-2), for every level
   * drawn: in each level's own units, in its group, so they scale with the
   * drawing like its boxes (2026-10-20, the owner's "everything should zoom
   * nicely"). What they say goes by size (`labelDetail`): every pin, else
   * the groups, else a summary; a note where a pin connects from NOTE_PX;
   * a text smaller than READ_PX on screen is hidden, never kept at a size.
   * A level's labels are built again only when what they say changes; a
   * zoom shows or hides each size of text (its group) and moves nothing.
   */
  drawLabels() {
    // Widths measured in the labels' own font, once per text (canvas measureText), so a label always holds its text.
    if (!this.labelFont) {
      const family = getComputedStyle(this.svg).fontFamily;
      const context = document.createElement('canvas').getContext('2d');
      if (family && context) {
        this.labelFont = `${LABEL_PX}px ${family}`;
        context.font = this.labelFont;
        setMeasure((text) => context.measureText(text).width);
      }
    }
    if (!this.drawn || !this.graph) return;
    for (const level of this.drawn.levels) {
      const drawn = this.groups.get(level.path);
      if (!drawn || !drawn.baked || drawn.layout !== level.layout) continue;
      this.levelLabels(level, drawn);
    }
  }

  /** The labels of `level` (a scene entry) in its group `drawn`: built when what they say changed, each size shown or hidden by the zoom. */
  levelLabels(level, drawn) {
    const k = level.transform.k;
    let detail = labelDetail(k);
    // A box dragged: its level's pins are each drawn, so each is named.
    if (detail === 'groups' && !level.collapsed) detail = 'pins';
    const notes = detail === 'pins' && notesAt(k);
    const hovered = this.hoveredBox && parentPath(this.hoveredBox) === level.path ? this.hoveredBox : null;
    const counts = countsShown(k) ? level.bundles : null;
    const key = [detail, notes, level.collapsed, level.openKey, this.traceVersion, hovered, drawn.baked, level.layout, counts];
    if (!drawn.labelKey || key.some((v, i) => v !== drawn.labelKey[i])) {
      drawn.labelKey = key;
      drawn.labelBoxes = this.labelBoxes(level, { detail, notes, hovered });
      drawn.sidesKey = null;
    }
    // A frame's names kept in the drawing area (2026-10-22: at deep zoom they went past its left edge, by the sidebar): placed again only when a side turns.
    const corner = toLocal(level.transform, { x: 0, y: 0 });
    const far = toLocal(level.transform, { x: this.viewport.w, y: this.viewport.h });
    const viewport = { x: corner.x, y: corner.y, w: far.x - corner.x, h: far.y - corner.y };
    const sides = frameSides(drawn.labelBoxes.boxes, detail, viewport);
    if (sides !== drawn.sidesKey) {
      drawn.sidesKey = sides;
      this.buildLabels(level, drawn, { detail, counts, viewport });
    }
    for (const g of drawn.sizes) {
      const px = Number(g.dataset.size) * k;
      const display = px >= READ_PX && !(g.dataset.outward && px > OUTWARD_MAX_PX) ? '' : 'none';
      if (g.style.display !== display) g.style.display = display;
    }
  }

  /** The boxes whose pins `level`'s labels name (`placeLabels`'), and each one's pins' addresses: `{boxes, addresses}`. */
  labelBoxes(level, { detail, notes, hovered }) {
    const boxes = [];
    const addresses = [];
    for (const node of level.layout.nodes) {
      // A panel control names its own pins (`controlElement`).
      if (node.kind === 'control') continue;
      const frame = node.kind !== 'instance';
      const instance = `${level.path}/${node.name}`;
      if (frame ? !level.path : !node.composite) continue;
      // An open composite's box keeps its pins named, outside its edge (its inside drawn in it, its frame named there too).
      const open = !frame && this.drawn.open.has(instance);
      if (open && detail === 'summary') continue;
      const at = (p) => ({ name: p.name, x: p.x, y: p.y });
      // A chip's top pins (ADR 0047 §7) are named in their tooltips, not beside them: the labels lay out side pins.
      const side = (p) => p.side !== 'top';
      const box = { kind: frame ? node.kind : 'instance', id: node.id, name: node.name, rect: { x: node.x, y: node.y, w: node.w, h: node.h }, ins: node.ins.filter(side).map(at), outs: node.outs.map(at), texts: new Map(), header: HEADER, outward: open };
      // Its port groups (M2.13-2): a box's collapse with the level; a frame's (the same groups) are named as runs.
      if (node.groups && !node.topOrder) {
        box.groups = node.groups;
        box.collapsed = level.collapsed;
      } else if (frame) box.groups = this.frameGroups(level.level, node);
      const pinAddress = (name) => (frame ? `${level.path}.${name}` : `${instance}.${name}`);
      for (const p of [...node.ins, ...node.outs]) box.texts.set(p.name, notes && !open ? this.pinLabel(!frame, pinAddress(p.name), p.name, hovered === instance) : p.name);
      boxes.push(box);
      addresses.push(pinAddress);
    }
    return { boxes, addresses };
  }

  /** `level`'s labels (its boxes' as `labelBoxes` gave them, a frame's kept in `viewport`, the level's units) drawn in its group `drawn`. */
  buildLabels(level, drawn, { detail, counts, viewport }) {
    const baked = drawn.baked;
    const m = baked.m;
    const { boxes, addresses } = drawn.labelBoxes;
    const labels = levelLabels(boxes, detail, viewport);
    // A bundle's count (M2.13-2): along its curve where no other label is, else moved off it, never left out.
    if (counts) {
      const list = counts.filter((item) => item.kind === 'bundle').map((item) => ({ text: String(item.count), at: countPlaces(item) }));
      labels.push(...levelCounts(labels, list, COUNT_UNITS));
    }
    const pins = this.tracing?.result?.pins;
    const bySize = new Map();
    // A box's labels in a group of their own (per size), by its node's id, so a drag moves them with it (ui/lib/schematic-drag.js).
    const owned = ownedLabels();
    for (const label of labels) {
      const shown = label.shown ?? label.text;
      if (!shown) continue;
      const f = label.scale ?? 1;
      const size = LABEL_PX * f;
      const outward = Boolean(boxes[label.pins[0]?.box]?.outward);
      const group = `${size}${outward ? ' outward' : ''}`;
      let sized = bySize.get(group);
      if (!sized) {
        sized = el('g', { 'data-size': size, ...(outward ? { 'data-outward': '1' } : {}) });
        bySize.set(group, sized);
      }
      const g = owned.group(sized, group, labelOwners(boxes, label), () => el('g'));
      const one = label.pins.length === 1 ? label.pins[0] : null;
      const traced = Boolean(pins && label.pins.some((p) => pins.has(addresses[p.box](p.name))));
      const noted = Boolean(one && label.text !== one.name);
      const kind = label.count ? 'count' : `${label.align}${traced ? ' traced' : ''}${noted ? ' noted' : ''}`;
      if (label.count || label.align === 'centre' || traced || noted) {
        const r = bakedRect(baked, { x: label.x0, y: label.y0, w: label.x1 - label.x0, h: label.y1 - label.y0 });
        if (r) g.append(el('rect', { class: `lbg ${kind}`, ...r, rx: (label.count ? 6 : 4) * f * m }));
      }
      const pad = 3 * f;
      const x = label.align === 'left' ? label.x0 + pad : label.align === 'right' ? label.x1 - pad : (label.x0 + label.x1) / 2;
      const anchor = label.align === 'left' ? 'start' : label.align === 'right' ? 'end' : 'middle';
      shown.split('\n').forEach((line, i) => {
        const at = bakedPoint(baked, { x, y: label.y0 + PITCH_PX * f * (i + 0.5) + 0.34 * size });
        // A halo of the background's colour around its letters (as wide as the text is large), so a label reads over wires.
        const text = el('text', { class: `lbl ${kind}`, x: at.x, y: at.y, 'font-size': size * m, 'stroke-width': 0.3 * size * m, 'text-anchor': anchor }, line);
        if (shown !== label.text && i === 0) text.append(el('title', {}, label.text));
        g.append(text);
      });
    }
    drawn.sizes = [...bySize.values()];
    drawn.labelCache = owned.cache;
    drawn.labels.replaceChildren(...drawn.sizes);
  }

  /** A frame's pins in its composite's groups (as its box outside, `portGroups`), per level layout. */
  frameGroups(module, node) {
    this.frameGroupsOf ??= new WeakMap();
    let groups = this.frameGroupsOf.get(node);
    if (!groups) {
      const facts = exportFacts(this.graph?.composites?.[module] ?? null);
      groups = { ins: portGroups(node.ins, facts), outs: portGroups(node.outs, facts) };
      this.frameGroupsOf.set(node, groups);
    }
    return groups;
  }

  /**
   * The links across the edge of the composite whose inside `level` is,
   * open in place (2026-10-20, `boundaryLinks`): from each of its box's
   * pins to its frame's pin of the same port, coloured as the port, traced
   * with it. None for the top level.
   */
  linkElements(level, baked) {
    const parent = level.parent;
    if (!parent) return [];
    const name = level.path.slice(level.path.lastIndexOf('/') + 1);
    const node = parent.layout.nodes.find((n) => n.kind === 'instance' && n.name === name);
    const anchors = parent.collapsed && node?.groups ? groupAnchors(node) : null;
    return boundaryLinks(node, level.layout, anchors).map((l) => {
      const dx = Math.max(Math.abs(l.to.x - l.from.x) / 2, 1);
      const c1 = { x: l.from.x + dx, y: l.from.y };
      const c2 = { x: l.to.x - dx, y: l.to.y };
      const points = [];
      for (let i = 0; i <= 16; i++) {
        const t = i / 16;
        const u = 1 - t;
        points.push({
          x: u * u * u * l.from.x + 3 * u * u * t * c1.x + 3 * u * t * t * c2.x + t * t * t * l.to.x,
          y: u * u * u * l.from.y + 3 * u * u * t * c1.y + 3 * u * t * t * c2.y + t * t * t * l.to.y,
        });
      }
      return el('path', { class: `wire link ${l.shape}`, d: bakedPath(baked, points), 'data-address': `${level.path}.${l.name}` });
    });
  }
}
