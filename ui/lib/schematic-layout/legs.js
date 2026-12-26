// The plate’s binding legs and rows: the pins on a chip’s top, and the buses between rows.

import { PU, STUB, TRACK } from '../board-layout.js';
import { simplify } from '../board-route.js';
import { COMB, combDepth } from './finish.js';
import { CHAR, HEADER, MIN_WIDTH, PAD, ROW, TOP_PAD, TOP_PITCH } from './sizes.js';
import { anchor } from './graph.js';

/** Between a card's controls and a chip below them: room for the comb's collector. */
export const COMB_GAP = 24;

/** …and room for its connector's ribbon (ADR 0047 phase 5): its lanes and the comb's line, when it has one. */
export const combGap = (node) => (node.connector && node.legPlan ? Math.max(COMB_GAP, Math.ceil((2 * combDepth(node.connector.count) + COMB) / PU) * PU) : COMB_GAP);

/** A chip keeps this far from a control (a track or two around it)… */
export const CONTROL_ROOM = 16;

/** …and this far from another chip (a channel for the wires between them). */
export const CHIP_ROOM = 32;

/** A chip keeps this far from a card's edge inside it. */
export const CARD_PAD = 8;

/**
 * The parameters of each chip a via binds on its top edge (ADR 0047 §7,
 * the coordinator's design of 2026-10-30): ordered by their via's x, then
 * y (so a card's comb of legs never crosses itself), a parameter no via
 * binds after them in its order; the chip as wide as they need at
 * TOP_PITCH, as tall as its ports need.
 */
export function topPins(nodes, legs, edges = [], controlRects = []) {
  // A chip whose legs gather as ribbons (ADR 0047 phase 5): its top pins in its ribbons' order (`legPlan`), so none cross.
  const planned = new Map();
  for (const node of nodes) {
    if (node.kind !== 'instance' || node.face || !node.composite) continue;
    const plan = legPlan(legs.filter((l) => l.writes && l.chip === node.id), controlRects);
    if (!plan) continue;
    node.legPlan = plan;
    const rank = new Map();
    plan.order.forEach((l, i) => {
      if (!rank.has(l.pin.port)) rank.set(l.pin.port, i);
    });
    planned.set(node.id, rank);
  }
  const at = new Map();
  for (const l of legs) {
    if (!l.writes) continue;
    const r = l.control.control.rect;
    const key = `${l.chip}\n${l.pin.port}`;
    const prev = at.get(key);
    if (!prev || r.x < prev.x || (r.x === prev.x && r.y < prev.y)) at.set(key, { x: r.x + r.w / 2, y: r.y });
  }
  for (const node of nodes) {
    if (node.kind !== 'instance' || node.face) continue;
    // A parameter a wire drives (and no via sets) stays an input on its left side: its wire comes from the flow, not from above.
    const driven = new Set(edges.filter((e) => e.to.node === node.id).map((e) => e.to.port));
    const params = node.ins.filter((p) => p.parameter && (at.has(`${node.id}\n${p.name}`) || !driven.has(p.name)));
    if (!params.length || !params.some((p) => at.has(`${node.id}\n${p.name}`))) continue;
    const keyed = params.map((p, i) => ({ p, i, v: at.get(`${node.id}\n${p.name}`) ?? null }));
    const rank = planned.get(node.id);
    keyed.sort((a, b) => (a.v ? 0 : 1) - (b.v ? 0 : 1) || (rank && a.v && b.v ? rank.get(a.p.name) - rank.get(b.p.name) : 0) || (a.v && b.v ? a.v.x - b.v.x || a.v.y - b.v.y : 0) || a.i - b.i);
    node.topOrder = new Map(keyed.map((k, i) => [k.p.name, i]));
    const sides = Math.max(1, node.ins.length - params.length, node.outs.length);
    // As wide as its title, its side pins' names and its top pins need (the parameters' names are no longer beside it).
    const longest = (list) => Math.max(0, ...list.map((p) => p.name.length));
    const under = (node.subtitle ?? node.module).length;
    node.w = Math.ceil(Math.max(MIN_WIDTH, CHAR * Math.max(node.name.length, node.module.length, under) + 2 * PAD, CHAR * (longest(node.ins.filter((p) => !params.includes(p))) + longest(node.outs)) + 4 * PAD, 2 * TOP_PAD + (params.length - 1) * TOP_PITCH));
    node.h = HEADER + ROW * (sides + (node.slot ? 1 : 0)) + PAD;
  }
}

/** A chip with this many legs or more (its die's connector's) gathers them as ribbons (ADR 0047 phase 5). */
const RIBBON_LEGS = 4;

/**
 * The ribbons of a chip's legs (ADR 0047 phase 5, the owner: "bundle the
 * synth's knobs' legs into ribbon cables"): its vias in rows (by their
 * controls' tops), each row's legs dropping into one horizontal ribbon in
 * the gutter below the row, the rows' ribbons joining one vertical ribbon
 * in a channel through the plate's controls (a gap free of controls from
 * the first row down past the last, nearest the vias' middle, wide enough
 * for them all), which runs down to the chip's connector. `{rows: [{y,
 * legs}], x, order}`: each row's ribbon's line, the channel's x, and the
 * legs in the order their pins take on the chip's edge (so no two cross:
 * per row west of the channel and east of it, each by its via's x, the
 * lower rows outside the upper), or null where the plate gives no channel.
 */
function legPlan(chipLegs, controlRects) {
  if (chipLegs.length < RIBBON_LEGS) return null;
  const rectOfLeg = (l) => l.control.control.rect;
  const sorted = [...chipLegs].sort((a, b) => rectOfLeg(a).y - rectOfLeg(b).y || rectOfLeg(a).x - rectOfLeg(b).x);
  const rows = [];
  for (const l of sorted) {
    const r = rectOfLeg(l);
    const row = rows.at(-1);
    if (row && r.y - row.y0 <= 2 * PU) row.legs.push(l);
    else rows.push({ y0: r.y, legs: [l] });
  }
  // Rows of one via each (a column: a drum voice's) need no ribbon: the maze's comb serves them.
  if (!rows.some((r) => r.legs.length >= 2)) return null;
  const x0 = Math.min(...chipLegs.map((l) => rectOfLeg(l).x));
  const x1 = Math.max(...chipLegs.map((l) => rectOfLeg(l).x + rectOfLeg(l).w));
  for (const row of rows) {
    // The row's bottom: every control in its band; the gutter below it, to the next control under it.
    const band = controlRects.filter((r) => Math.abs(r.y - row.y0) <= 2 * PU);
    row.bottom = Math.max(...band.map((r) => r.y + r.h), ...row.legs.map((l) => rectOfLeg(l).y + rectOfLeg(l).h));
    const below = controlRects.filter((r) => r.y >= row.bottom - 1 && r.x < x1 + 400 && r.x + r.w > x0 - 400).map((r) => r.y);
    const next = below.length ? Math.min(...below) : row.bottom + 2 * COMB;
    row.y = Math.round((row.bottom + Math.min(next, row.bottom + 2 * COMB)) / 2);
  }
  const top = rows[0].y;
  const floor = rows.at(-1).bottom;
  // The channel: a gap free of controls from the first row's ribbon down past the last row, wide enough for every lane.
  // (its lanes pack as close as a unit apart in a narrow one, a ribbon cable's conductors: `laneWires` keeps them off the
  // controls beside it; better there, beside the vias, than round the card's edge).
  const need = Math.max(3 * PU, chipLegs.length);
  const across = controlRects.filter((r) => r.y < floor && r.y + r.h > top).map((r) => [r.x, r.x + r.w]).sort((a, b) => a[0] - b[0]);
  const merged = [];
  for (const [a, b] of across) {
    if (merged.length && a <= merged.at(-1)[1]) merged.at(-1)[1] = Math.max(merged.at(-1)[1], b);
    else merged.push([a, b]);
  }
  const gaps = [];
  let from = x0 - 400;
  for (const [a, b] of merged) {
    if (a - from >= need) gaps.push([from, a]);
    from = Math.max(from, b);
  }
  if (x1 + 400 - from >= need) gaps.push([from, x1 + 400]);
  const cx = chipLegs.reduce((sum, l) => sum + rectOfLeg(l).x + rectOfLeg(l).w / 2, 0) / chipLegs.length;
  // The point of each gap nearest the vias' middle (kept `need / 2` from its sides).
  const spots = gaps.map(([a, b]) => Math.round(Math.min(b - need / 2, Math.max(a + need / 2, cx))));
  if (!spots.length) return null;
  const x = spots.reduce((best, v) => (Math.abs(v - cx) < Math.abs(best - cx) ? v : best), spots[0]);
  let order = [];
  for (const row of rows) {
    const mid = (l) => rectOfLeg(l).x + rectOfLeg(l).w / 2;
    const west = row.legs.filter((l) => mid(l) < x).sort((a, b) => mid(a) - mid(b));
    const east = row.legs.filter((l) => mid(l) >= x).sort((a, b) => mid(a) - mid(b));
    order = [...west, ...order, ...east];
  }
  return { rows: rows.map((r) => ({ y: r.y, legs: r.legs })), x, order, floor };
}

/** Chips side by side at one height (within PU), three or more: rows, each left to right. */
export function rowsOf(chips, edges = []) {
  const rows = [];
  for (const c of [...chips].sort((a, b) => a.y - b.y || a.x - b.x)) {
    const row = rows.find((r) => Math.abs(r[0].y - c.y) <= PU);
    if (row) row.push(c);
    else rows.push([c]);
  }
  // A chip feeding three or more of its row (the sequencer) is the row's source, not one of it.
  return rows
    .map((r) => r.filter((c) => new Set(edges.filter((e) => e.from.node === c.id && r.some((o) => o.id === e.to.node && o !== c)).map((e) => e.to.node)).size < 3))
    .filter((r) => r.length >= 3)
    .map((r) => r.sort((a, b) => a.x - b.x));
}

/**
 * The ordered buses of the board's rows (the coordinator's polish of
 * 2026-10-30), by construction never crossing themselves: a chip left of
 * a row feeding several of its chips sends its wires along tracks under
 * the row, the nearest chip's on top, each dropping from its pin farther
 * right the nearer its chip and rising into its chip's left pins (the
 * upper pin's riser farther left); the row's outputs into chips at its
 * right end (its mixers) run on tracks below those, the leftmost deepest,
 * rising into the mixer the nearer its edge the deeper. Each wire `i` →
 * its corners; a wire whose way meets a box is left to the maze.
 */
export function rowBuses(rows, edges, byId, boxes) {
  const out = new Map();
  const clear = (corners, ends) => {
    for (let k = 1; k < corners.length; k++) {
      const [p, q] = [corners[k - 1], corners[k]];
      const seg = { x: Math.min(p.x, q.x), y: Math.min(p.y, q.y), w: Math.abs(q.x - p.x) || 0.01, h: Math.abs(q.y - p.y) || 0.01 };
      for (const b of boxes) {
        if (ends.has(b.id) && (k === 1 || k === corners.length - 1)) continue;
        if (seg.x < b.x + b.w && b.x < seg.x + seg.w && seg.y < b.y + b.h && b.y < seg.y + seg.h) return false;
      }
    }
    return true;
  };
  const pin = (id, port, out2) => anchor(byId.get(id), port, out2);
  for (const row of rows) {
    const inRow = new Set(row.map((n) => n.id));
    const rowBottom = Math.max(...row.map((n) => n.y + n.h));
    const left = Math.min(...row.map((n) => n.x));
    // The sources left of the row feeding three or more of its chips.
    const sources = new Map();
    edges.forEach((e, i) => {
      const s = byId.get(e.from.node);
      if (!inRow.has(e.to.node) || inRow.has(e.from.node) || !s || s.x + s.w > left) return;
      if (!sources.has(s.id)) sources.set(s.id, []);
      sources.get(s.id).push(i);
    });
    let depth = rowBottom + 2 * TRACK;
    for (const [sid, list] of sources) {
      const targets = new Set(list.map((i) => edges[i].to.node));
      if (targets.size < 3) continue;
      const src = byId.get(sid);
      // Nets (one source pin) into each chip, the nearest chip first, then the upper pin.
      const nets = new Map();
      for (const i of list) {
        const e = edges[i];
        const key = `${e.from.port}\n${e.to.node}`;
        if (!nets.has(key)) nets.set(key, { port: e.from.port, chip: e.to.node, wires: [] });
        nets.get(key).wires.push(i);
      }
      const ordered = [...nets.values()].map((n) => ({ ...n, x: byId.get(n.chip).x, y: Math.min(...n.wires.map((i) => pin(n.chip, edges[i].to.port, false).y)) }));
      ordered.sort((a, b) => a.x - b.x || a.y - b.y);
      // The row's first chip, right beside its source, is joined straight (the maze's): the bus serves the others.
      const first = ordered[0]?.chip;
      if (ordered.length > 1 && byId.get(first).x - (src.x + src.w) < 4 * STUB) ordered.splice(0, ordered.filter((n) => n.chip === first).length);
      // The drops share the room between the source and the first riser: TRACK apart, closer when it is narrow.
      const room = Math.min(...row.map((n) => n.x)) - STUB / 2 - (src.x + src.w + STUB / 2);
      const pitch = Math.max(3, Math.min(TRACK, Math.floor(room / (ordered.length + 1))));
      const top = Math.max(depth, src.y + src.h + 2 * TRACK);
      const perChip = new Map();
      for (const n of ordered) perChip.set(n.chip, [...(perChip.get(n.chip) ?? []), n]);
      ordered.forEach((n, k) => {
        const trackY = top + k * TRACK;
        const a = pin(sid, n.port, true);
        const dropX = src.x + src.w + STUB / 2 + (ordered.length - k) * pitch;
        const mine = perChip.get(n.chip);
        const riserX = byId.get(n.chip).x - STUB - (mine.length - 1 - mine.indexOf(n)) * TRACK;
        for (const i of n.wires) {
          const b = pin(n.chip, edges[i].to.port, false);
          const corners = simplify([a, { x: dropX, y: a.y }, { x: dropX, y: trackY }, { x: riserX, y: trackY }, { x: riserX, y: b.y }, b]);
          if (clear(corners, new Set([sid, n.chip]))) out.set(i, corners);
        }
      });
      depth = top + ordered.length * TRACK + TRACK;
    }
    // The row's outputs into its mixers (chips right of it): the leftmost deepest.
    const right = Math.max(...row.map((n) => n.x + n.w));
    const outsByMixer = new Map();
    edges.forEach((e, i) => {
      const m = byId.get(e.to.node);
      if (!inRow.has(e.from.node) || !m || m.x < right) return;
      if (!outsByMixer.has(m.id)) outsByMixer.set(m.id, []);
      outsByMixer.get(m.id).push(i);
    });
    const outs = [...outsByMixer.values()].flat().sort((p, q) => byId.get(edges[q].from.node).x - byId.get(edges[p].from.node).x || p - q);
    // Shallow (right voices) first: k grows with depth.
    outs.forEach((i, k) => {
      const e = edges[i];
      const a = pin(e.from.node, e.from.port, true);
      const b = pin(e.to.node, e.to.port, false);
      const trackY = depth + k * TRACK;
      const dropX = a.x + STUB;
      // The deeper, the nearer the mixer's edge it rises.
      const sameMixer = outs.filter((j) => edges[j].to.node === e.to.node);
      const riserX = b.x - STUB - (sameMixer.length - 1 - sameMixer.indexOf(i)) * TRACK;
      const corners = simplify([a, { x: dropX, y: a.y }, { x: dropX, y: trackY }, { x: riserX, y: trackY }, { x: riserX, y: b.y }, b]);
      if (clear(corners, new Set([e.from.node, e.to.node]))) out.set(i, corners);
    });
  }
  return out;
}
