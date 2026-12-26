// What finishes a board: crossings, ribbons, combs and wires no channel had room for.

import { straighten } from '../board-straighten.js';
import { Maze } from '../board-maze.js';
import { formRibbons, placeRibbonLabels, RIBBON_CLEAR, ribbonName } from '../board-ribbon.js';
import { LANE as LANE_PITCH, laneWires } from '../board-lanes.js';
import { measure, orthGeometry, simplify, zCorners } from '../board-route.js';
import { MAZE_MARGIN, PARAMS, rectOf } from './die.js';
import { CHAR, HEADER, MIN_WIDTH } from './sizes.js';
import { least, most } from './graph.js';

/** A board's measures, its pins' `connected`, its bounds: what `layout` returns. */
export function finishBoard(nodes, wires, labels, bottom, board, crossings, { obstacles = [], area = null } = {}) {
  // ADR 0047 phase 4: a wire that found no way within the layout's budget is searched for again, around everything drawn; a net label only where none exists.
  // ADR 0047 phase 5 (the owner: "wires on every level, no labelled invisible nets"): a wire the layout left as a label is routed now.
  rescueLabelled(nodes, wires, labels, obstacles, area);
  // The note "Layered placement and channel routing" (2026-10-31): a chip's wire left as a staircase gets the simplest shape that fits.
  const net = (w) => (w.kind === 'binding' ? `bus:${w.from.node.startsWith('@control:') ? w.to.node : w.from.node}` : w.from.node === PARAMS && w.bus ? 'bus:params' : `${w.from.node}\n${w.from.port}`);
  const items = wires.filter((w) => !w.labelled).map((w) => ({ id: w.id, corners: w.corners, net: net(w), wire: w }));
  const solid = [...nodes.filter((n) => n.w > 0 && n.h > 0).map(({ id, x, y, w, h }) => ({ id, x, y, w, h })), ...obstacles.map((r, k) => ({ id: `@plate:${k}`, ...r }))];
  const straightened = straighten(items, solid, { eligible: (it) => it.wire.kind !== 'binding' && it.wire.from.node !== PARAMS, ends: (it) => [it.wire.from.node, it.wire.to.node] });
  for (const it of items) {
    const corners = straightened.get(it.id);
    if (!corners) continue;
    const vertical = corners.find((p, k) => k > 0 && corners[k - 1].x === p.x && corners[k - 1].y !== p.y);
    Object.assign(it.wire, { corners, trunkX: vertical?.x ?? null, ...orthGeometry(corners) });
  }
  // ADR 0047 phase 5: the wires into (or out of) a connector meet it as one comb.
  combConnectors(nodes, wires, obstacles);
  const ribbons = boardRibbons(nodes, wires, obstacles, labels);
  const metrics = boardMeasures(wires, labels, ribbons);
  const ends = { outs: new Set(wires.map((w) => `${w.from.node}\n${w.from.port}`)), ins: new Set(wires.map((w) => `${w.to.node}\n${w.to.port}`)) };
  for (const node of nodes) {
    for (const side of ['ins', 'outs']) node[side] = node[side].map((p) => ({ ...p, connected: ends[side].has(`${node.id}\n${p.name}`) }));
  }
  // A label's text reaches about CHAR per character from its stub.
  const xs = [...nodes.flatMap((n) => [n.x, n.x + n.w]), ...wires.flatMap((w) => [w.box.x0, w.box.x1]), ...labels.map((l) => (l.side === 'in' ? l.at.x - CHAR * l.text.length : l.at.x + CHAR * l.text.length))];
  const ys = [...nodes.flatMap((n) => [n.y, n.y + n.h]), ...wires.flatMap((w) => [w.box.y0, w.box.y1])];
  if (board.plate) {
    xs.push(0, board.plate.w);
    ys.push(0, board.plate.h);
  }
  const [bx0, bx1, by0, by1] = [least(xs, Infinity), most(xs, -Infinity), least(ys, Infinity), most(ys, -Infinity)];
  const bounds = xs.length ? { x: bx0, y: by0, w: bx1 - bx0, h: by1 - by0 } : { x: 0, y: 0, w: MIN_WIDTH, h: HEADER };
  return { nodes, wires, bounds, bottom, face: null, board: { labels, metrics, ribbons, plate: board.plate ?? null, crossings, obstacles, area } };
}

/**
 * The ribbons of a board's `wires` among `nodes` and the plate's
 * `obstacles` (ADR 0047 phase 4, ui/lib/board-ribbon.js): each member's
 * drawn geometry set (`display`, `curve`, `points`, `box`), its route
 * (`corners`) unchanged. Returns the ribbons.
 */
export function boardRibbons(nodes, wires, obstacles = [], labels = []) {
  const boxes = [...nodes.filter((n) => n.w > 0 && n.h > 0), ...obstacles];
  const all = wires.filter((w) => !w.labelled).map((w) => ({ id: w.id, corners: w.corners, net: mazeNet(w).net, wire: w }));
  const nameOf = (m) => (m.wire.kind === 'binding' ? String(m.wire.label).split(' ⇢ ')[0] : m.wire.from.node === PARAMS ? 'params' : m.wire.from.port);
  // The group whose ribbons share one label: a chip's legs, a die's connector.
  const groupOf = (net) => (net.startsWith('leg:') ? `legs:${net.split(':').at(-2)}` : net.startsWith(`${PARAMS}\n`) ? 'params' : null);
  // ADR 0047 phase 5: nets sharing a way (a chip's legs, a die's parameters, a wire run along another) each in a lane, a ribbon where three or more share it.
  const lanes = laneWires(all, { nameOf, isLeg: (net) => net.startsWith('leg:@control:'), ribbonName, groupOf, boxes });
  // Then side by side on their own tracks (phase 4), as the lanes draw them (a lane is never packed again: `RIBBON_NEAR`).
  // (never a connector's bus: its pins stand apart for the click, its wires leave them as a curtain, not packed again).
  const side = formRibbons(
    all.filter((w) => !w.wire.bus).map((w) => ({ ...w, corners: lanes.display.get(w.id) ?? w.corners })),
    boxes,
    { nameOf, endsOf: (m) => [m.wire.from.node, m.wire.to.node] },
  );
  // A lane's band keeps RIBBON_CLEAR from every chip and via (the plate's controls are the gutters' sides, not boxes on the board).
  const meets = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
  const chips = nodes.filter((n) => n.w > 0 && n.h > 0);
  const grown = (b) => ({ x: b.x - RIBBON_CLEAR, y: b.y - RIBBON_CLEAR, w: b.w + 2 * RIBBON_CLEAR, h: b.h + 2 * RIBBON_CLEAR });
  for (const r of side.ribbons) {
    const groups = new Set(r.members.map((m) => groupOf(m.net)));
    r.group = groups.size === 1 ? [...groups][0] : null;
  }
  // A lane's band ends square where its first member leaves it (the owner: "a wire leaves from the ribbon's side before its
  // end — not right"): along its axis, only where every member runs straight in its lane (`trimBand`).
  const kept = lanes.ribbons.map((r) => trimBand(r, lanes.display, all)).filter(Boolean);
  const ribbons = [...kept.filter((r) => !chips.some((b) => meets(r.band, grown(b)))), ...side.ribbons];
  // A connector's ribbon is labelled by its connector (`params ×n` on the package): one label, its count.
  const connected = new Set(nodes.filter((n) => n.connector).map((n) => `legs:${n.id}`));
  if (nodes.some((n) => n.id === PARAMS && n.connector)) connected.add('params');
  for (const r of ribbons) if (connected.has(r.group)) r.label = null;
  const display = new Map([...lanes.display, ...side.display]);
  // Their labels off every box, a via's name and the net labels (`placeRibbonLabels`).
  const texts = [...boxes.map((b) => ({ x: b.x - 2, y: b.y - (b.via ? 10 : 2), w: b.w + 4, h: b.h + (b.via ? 12 : 4) })), ...labels.map((l) => ({ x: l.side === 'in' ? l.at.x - CHAR * l.text.length : l.at.x, y: l.at.y - 9, w: CHAR * l.text.length, h: 12 }))];
  placeRibbonLabels(ribbons, texts);
  for (const w of wires) {
    const shown = display.get(w.id);
    if (shown) {
      // Square corners (ADR 0047 phase 5: lanes a unit or three apart would cross one another's rounded turns: a twist).
      w.display = shown;
      Object.assign(w, orthGeometry(shown, 0));
    } else if (w.display) {
      delete w.display;
      Object.assign(w, orthGeometry(w.corners));
    }
  }
  return ribbons;
}

/**
 * Lane ribbon `r` (ui/lib/board-lanes.js) cut to where all its members run
 * straight along it inside its band (each member's longest drawn segment
 * on the band's axis within it; their common stretch), so none leaves it
 * from its side before its end; null when that is shorter than a band.
 */
function trimBand(r, display, all) {
  const h = r.axis === 'h';
  const [b0, b1] = h ? [r.band.x, r.band.x + r.band.w] : [r.band.y, r.band.y + r.band.h];
  const [c0, c1] = h ? [r.band.y, r.band.y + r.band.h] : [r.band.x, r.band.x + r.band.w];
  let lo = b0;
  let hi = b1;
  const nets = new Set(r.members.map((m) => m.net));
  for (const w of all) {
    if (!nets.has(w.net)) continue;
    const c = display.get(w.id) ?? w.corners;
    let best = null;
    for (let k = 1; k < c.length; k++) {
      const [p, q] = [c[k - 1], c[k]];
      const along = h ? p.y === q.y : p.x === q.x;
      const at = h ? p.y : p.x;
      if (!along || at < c0 || at > c1) continue;
      const s0 = Math.max(b0, Math.min(h ? p.x : p.y, h ? q.x : q.y));
      const s1 = Math.min(b1, Math.max(h ? p.x : p.y, h ? q.x : q.y));
      if (s1 > s0 && (!best || s1 - s0 > best[1] - best[0])) best = [s0, s1];
    }
    if (!best) return null;
    lo = Math.max(lo, best[0]);
    hi = Math.min(hi, best[1]);
  }
  if (hi - lo < 24) return null;
  return { ...r, band: h ? { ...r.band, x: lo, w: hi - lo } : { ...r.band, y: lo, h: hi - lo }, length: hi - lo };
}

/** A board's measures (ADR 0047 §6.6): of its routes, a leg's bus one net (its ribbons, `board.ribbons`, are counted apart). */
export function boardMeasures(wires, labels, ribbons = []) {
  const m = measure(
    // A connector's ribbon (ADR 0047 phase 5) is one net, as a chip's legs are: its lanes keep its members apart.
    wires.map((w) => ({ net: w.kind === 'binding' ? `bus:${w.from.node.startsWith('@control:') ? w.to.node : w.from.node}` : w.from.node === PARAMS && w.bus ? 'bus:params' : `${w.from.node}\n${w.from.port}` })),
    wires.map((w) => ({ corners: w.corners })),
    labels,
  );
  return m;
}

/** A connector's comb runs this far from its edge (layout units) past half its ribbon's width (its lanes LANE apart). */
export const COMB = 16;

/** How far from its edge the comb of a connector of `count` pins runs. */
export const combDepth = (count) => COMB + (count * LANE_PITCH) / 2;

/**
 * The wires of a connector combed (ADR 0047 phase 5, the owner: "ribbons
 * can go into the chips"): each wire into a package's connector pin (out
 * of a die's strip's) runs, from where its route last meets the comb's line
 * COMB outside the edge, along that line to above its pin and straight in,
 * so all of them reach the connector as one ribbon, each peeling off at its
 * pin (lanes, ui/lib/board-lanes.js). Kept as routed where the comb's line
 * would pass over a box or the route never meets it. Deterministic.
 */
function combConnectors(nodes, wires, obstacles) {
  const boxes = [...nodes.filter((n) => n.w > 0 && n.h > 0), ...obstacles];
  const clearH = (y, x0, x1, own) => !boxes.some((b) => b !== own && y > b.y - 2 && y < b.y + b.h + 2 && Math.max(x0, x1) > b.x - 2 && Math.min(x0, x1) < b.x + b.w + 2);
  // Where corners `c` last meet the horizontal line y (scanning from its end), as an index and point, or null.
  const lastMeet = (c, y) => {
    for (let k = c.length - 1; k > 0; k--) {
      const p = c[k - 1];
      const q = c[k];
      if (p.x === q.x && Math.min(p.y, q.y) <= y && Math.max(p.y, q.y) >= y) return { k, at: { x: p.x, y } };
      if (p.y === q.y && p.y === y) return { k, at: { x: q.x, y } };
    }
    return null;
  };
  for (const node of nodes) {
    const strip = node.id === PARAMS && node.connector;
    if (!node.connector || (node.kind !== 'instance' && !strip)) continue;
    const count = node.connector.count;
    const y = strip ? node.y + combDepth(count) : node.y - combDepth(count);
    for (const w of wires) {
      if (w.labelled) continue;
      const into = !strip && w.to.node === node.id && node.ins.some((p) => p.name === w.to.port && p.side === 'top');
      const outOf = strip && w.from.node === PARAMS;
      if (!into && !outOf) continue;
      const c = outOf ? [...w.corners].reverse() : w.corners;
      const pin = c.at(-1);
      const meet = lastMeet(c.slice(0, -1).concat([{ x: c.at(-2)?.x ?? pin.x, y: pin.y }]), y);
      if (!meet || !clearH(y, meet.at.x, pin.x, strip ? null : node)) continue;
      const combed = simplify([...c.slice(0, meet.k), meet.at, { x: pin.x, y }, pin]);
      const corners = outOf ? combed.reverse() : combed;
      Object.assign(w, { corners, ...orthGeometry(corners) });
    }
  }
}

/** A labelled wire's second search (ADR 0047 phase 4) may visit this many states. */
const RESCUE_STATES = 8000;

/** The net a board's wire belongs to for the maze: a leg's own, in its chip's bus; else its source pin's. */
export function mazeNet(w) {
  if (w.kind === 'binding') {
    const chip = String(w.from.node).startsWith('@control:') ? w.to.node : w.from.node;
    return { net: `leg:${w.from.node}:${w.from.port}:${w.to.node}:${w.to.port}`, bus: `bus:${chip}` };
  }
  return { net: `${w.from.node}\n${w.from.port}`, bus: w.bus ?? null };
}

/**
 * The labelled wires of a board searched for again (ADR 0047 phase 4, the
 * owner's "no labels where a wire can go"): the maze over every box, the
 * plate's `obstacles` and every wire already drawn, with RESCUE_STATES, the
 * shortest first (ties by id); within `area` (a die's rectangle) when given.
 * A wire found is drawn whole and its labels go. Deterministic.
 */
function rescueLabelled(nodes, wires, labels, obstacles, area) {
  const lost = wires.filter((w) => w.labelled && w.ends);
  if (!lost.length) return;
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const boxes = [...nodes.filter((n) => n.w > 0 && n.h > 0).map(({ id, x, y, w, h }) => ({ id, x, y, w, h })), ...obstacles];
  const segments = [];
  for (const w of wires) {
    if (w.labelled) continue;
    const { net } = mazeNet(w);
    for (let k = 1; k < w.corners.length; k++) segments.push(Object.assign([w.corners[k - 1], w.corners[k]], { net }));
  }
  for (const l of labels) if (!lost.some((w) => w.id === l.wire)) segments.push(Object.assign([l.corners[0], l.corners[1]], { net: l.net }));
  const pins = nodes.flatMap((n) => [...n.ins.map((p) => ({ x: p.x, y: p.y, side: p.side ?? 'left' })), ...n.outs.map((p) => ({ x: p.x, y: p.y, side: p.side ?? 'right' }))]);
  const xs = boxes.flatMap((b) => [b.x, b.x + b.w]);
  const ys = boxes.flatMap((b) => [b.y, b.y + b.h]);
  const bounds = area ?? { x0: least(xs, 0) - MAZE_MARGIN, x1: most(xs, 0) + MAZE_MARGIN, y0: least(ys, 0) - MAZE_MARGIN, y1: most(ys, 0) + MAZE_MARGIN };
  const pinOf = (w, out) => {
    const node = byId.get(out ? w.from.node : w.to.node);
    const port = out ? w.from.port : w.to.port;
    return (out ? node?.outs : node?.ins)?.find((p) => p.name === port) ?? (out ? w.ends.a : w.ends.b);
  };
  const ends = lost.map((w) => ({ w, a: pinOf(w, true), b: pinOf(w, false) }));
  const maze = new Maze(boxes, ends.flatMap((e) => [e.a, e.b]), segments, bounds, pins);
  ends.sort((p, q) => Math.abs(p.a.x - p.b.x) + Math.abs(p.a.y - p.b.y) - (Math.abs(q.a.x - q.b.x) + Math.abs(q.a.y - q.b.y)) || p.w.id - q.w.id);
  const found = new Set();
  for (const { w, a, b } of ends) {
    const { net, bus } = mazeNet(w);
    const own = [byId.get(w.from.node), byId.get(w.to.node)].filter((n) => n?.kind === 'control').flatMap((n) => [n.control?.rect, rectOf(n)].filter(Boolean));
    const share = wires.filter((o) => o !== w && !o.labelled && o.to.node === w.to.node && o.to.port === w.to.port).map((o) => mazeNet(o).net);
    // The layout's own search found no way within its budget: a second one over the whole level, with every wire drawn in it (never along another net, never turning where one passes: no false junction).
    // ADR 0047 phase 5 (wires on every level, no label): a relaxed search, which may run along another net (drawn in a lane beside
    // it, ui/lib/board-lanes.js) at a high cost; a far one with a larger budget.
    const ask = { bus, own, share, from: a.side ?? 'right', into: b.side ?? 'left', relaxed: true };
    // Past every budget, the plain orthogonal way (never seen on the example projects): a wire still, never a label.
    const corners = maze.route(a, b, net, { ...ask, budget: RESCUE_STATES }) ?? maze.route(a, b, net, { ...ask, budget: 8 * RESCUE_STATES }) ?? zCorners(a, b);
    const clean = simplify(corners);
    const vertical = clean.find((p, k) => k > 0 && clean[k - 1].x === p.x && clean[k - 1].y !== p.y);
    Object.assign(w, { corners: clean, labelled: false, trunkX: vertical?.x ?? null, ...orthGeometry(clean) });
    delete w.whole;
    found.add(w.id);
  }
  // No net is drawn as a label (ADR 0047 phase 5: "wires on every level, no labelled invisible nets").
  labels.length = 0;
}

/** A board's wire: its edge `e`, its routing ask `w`, its route `r`. */
export function boardWire(id, e, w, r) {
  const vertical = r.corners.find((p, k) => k > 0 && r.corners[k - 1].x === p.x && r.corners[k - 1].y !== p.y);
  const wire = {
    id,
    from: e.from,
    to: e.to,
    written: e.written,
    kind: e.kind,
    shape: e.shape,
    converters: e.converters,
    scale: e.scale,
    dashed: e.converters.length > 0,
    feedback: w.feedback,
    reversed: w.feedback,
    label: e.label,
    lane: w.lane,
    under: w.under,
    orth: true,
    ends: { a: { x: w.a.x, y: w.a.y }, b: { x: w.b.x, y: w.b.y } },
    trunkX: vertical?.x ?? null,
    labelled: Boolean(r.labelled),
    corners: r.corners,
    ...orthGeometry(r.corners),
  };
  // Drawn whole while traced or selected (the same id: its element is built again).
  if (r.labelled) wire.whole = { ...wire, labelled: false, whole: true, corners: r.whole, ...orthGeometry(r.whole) };
  return wire;
}
