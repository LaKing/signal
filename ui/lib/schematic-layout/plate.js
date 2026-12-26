// A board under its front panel: the chips placed under the controls they are bound to.

import { CLEARANCE, near, placeNear, PU, ring, STUB, TRACK } from '../board-layout.js';
import { Maze } from '../board-maze.js';
import { LABEL_STUB, NET_DESTS, simplify, zCorners } from '../board-route.js';
import { CARD_PAD, CHIP_ROOM, combGap, CONTROL_ROOM, rowBuses, rowsOf, topPins } from './legs.js';
import { GLOBAL_FANOUT, MAZE_MARGIN, PLATE_GAP, rectOf, storedAt } from './die.js';
import { anchor, least, most } from './graph.js';
import { levelBottom } from './drag.js';
import { boardWire, combDepth } from './finish.js';

/** A card's margins beside the plate are at most this wide. */
const MARGIN_W = 960;

/** A section reaches this far past what lies in it. */
const SECTION_PAD = 16;

/**
 * Chip `node` at the free spot nearest `target` (whole plate units, a
 * fixed spiral) that lies wholly in one of `windows` (`[{x, y, w, h}]`),
 * `free(box)` saying whether a spot is free: `{x, y}`, or null.
 */
function placeIn(node, target, windows, free) {
  const x0 = Math.round(target.x / PU) * PU;
  const y0 = Math.round(target.y / PU) * PU;
  windows = windows.filter((w) => w.w >= node.w && w.h >= node.h);
  if (!windows.length) return null;
  const fits = (b) => windows.some((w) => b.x >= w.x && b.y >= w.y && b.x + b.w <= w.x + w.w && b.y + b.h <= w.y + w.h);
  // A row moves more than a column: the cost dx² + 4·dy², the cheapest free spot of the rings up to twice the first's.
  let best = null;
  // No farther than the windows reach.
  let last = 0;
  for (const w of windows) last = Math.max(last, Math.abs(w.x - x0), Math.abs(w.x + w.w - x0), Math.abs(w.y - y0), Math.abs(w.y + w.h - y0));
  // The spiral steps two plate units: a spot a unit off is no better, and the search is four times shorter.
  const step = 2 * PU;
  last = Math.min(80, Math.ceil(last / step));
  for (let r = 0; r <= last; r++) {
    // A ring's cheapest cell costs r² (along x): past the best found, nothing nearer is left (the result is the same, sooner).
    if (best && r * r >= best.cost) break;
    for (const [dx, dy] of ring(r)) {
      const cost = dx * dx + 4 * dy * dy;
      if (best && cost >= best.cost) continue;
      const box = { x: x0 + dx * step, y: y0 + dy * step, w: node.w, h: node.h };
      if (!fits(box) || !free(box)) continue;
      best = { cost, x: box.x, y: box.y };
      last = Math.min(last, 2 * r + 1);
    }
  }
  return best && { x: best.x, y: best.y };
}

/** The card (`{x, y, w, h}`) holding the middle of `box`, or null. */
function cardOf(cards, box) {
  const cx = box.x + box.w / 2;
  const cy = box.y + box.h / 2;
  return cards.find((c) => cx >= c.x && cx <= c.x + c.w && cy >= c.y && cy <= c.y + c.h) ?? null;
}

/**
 * Chip `node` placed under its vias (`rects`, the controls' rectangles):
 * first inside their card below their bounding box, then just below the
 * card, each time centred under their middle and pushed sideways only as
 * far as it must; else the nearest free spot of the spiral. `free(box)`
 * says whether a spot is free. `{x, y}`.
 */
function underVias(node, rects, cards, free, controlRects = rects) {
  const x0 = Math.min(...rects.map((r) => r.x));
  const x1 = Math.max(...rects.map((r) => r.x + r.w));
  const y1 = Math.max(...rects.map((r) => r.y + r.h));
  const cx = rects.reduce((s, r) => s + r.x + r.w / 2, 0) / rects.length;
  const card = cardOf(cards, { x: x0, y: y1 - 1, w: x1 - x0, h: 1 });
  const snap = (v) => Math.round(v / PU) * PU;
  const scan = (yFrom, yTo, xLo, xHi, reachX) => {
    for (let y = snap(yFrom); y <= yTo; y += PU) {
      for (let k = 0; k <= reachX; k++) {
        for (const sign of k ? [1, -1] : [1]) {
          const x = snap(cx - node.w / 2) + sign * k * PU;
          if (x < xLo || x + node.w > xHi) continue;
          if (free({ x, y, w: node.w, h: node.h })) return { x, y };
        }
      }
    }
    return null;
  };
  if (card) {
    // (a) In its card, below all its card's controls (the card's chips in one row), pushed sideways a little at most.
    let floor = y1;
    for (const r of controlRects) if (cardOf([card], r) && r.y + r.h > floor) floor = r.y + r.h;
    // The nearest free spot to its place in the row (right under its vias), in a window: beside the row (past the plate's edge too) before a row lower.
    const x0w = snap(cx - node.w / 2);
    const y0w = snap(floor + combGap(node));
    const cands = [];
    for (let dy = 0; dy <= 40; dy++) {
      if (y0w + dy * PU + node.h > card.y + card.h - CARD_PAD) break;
      for (let dx = -40; dx <= 40; dx++) cands.push([dx * dx + 4 * dy * dy, dy, dx]);
    }
    cands.sort((p, q) => p[0] - q[0] || p[1] - q[1] || p[2] - q[2]);
    for (const [, dy, dx] of cands) {
      const at = { x: x0w + dx * PU, y: y0w + dy * PU };
      if (free({ ...at, w: node.w, h: node.h })) return at;
    }
    // (b) Just below its card.
    const below = scan(card.y + card.h + combGap(node) / 2, card.y + card.h + 640, -Infinity, Infinity, 24);
    if (below) return below;
  } else {
    const below = scan(y1 + combGap(node), y1 + 640, -Infinity, Infinity, 24);
    if (below) return below;
  }
  return null;
}

/**
 * The board over a plate (ADR 0047 §5–6, the coordinator's design after
 * the owner's verdict of 2026-10-30): each chip its vias bind goes
 * directly under its own controls (`underVias`), its parameters on its top
 * edge (`topPins`); each other chip by flow among its neighbours (the
 * middle of those placed, in the order of the layers), at the nearest free
 * spot. Its vias' legs drop through the gap below their row to a collector
 * into the chip's top pins (a comb, by the maze router), the chips' wires
 * run between and around them (the maze router, ordered shortest first);
 * nothing under a control or a chip. Only a fan-out of NET_DESTS or more,
 * a global net or a wire with no way are labels.
 */
export function plateBoard({ nodes, byId, edges, back, ranks, panel, legs, controlRects, board, positions, factsOf, widen = () => {} }) {
  topPins(nodes, legs, edges, controlRects);
  widen();
  const cards = (board.cards ?? []).filter((c) => c.w > 0 && c.h > 0);
  const placed = [];
  // A chip keeps room around it for the wires: from a control CONTROL_ROOM, from another chip CHIP_ROOM.
  // The controls in buckets of BUCKET units, so a spot asks only those near it (the same answer, sooner: the spiral asks thousands).
  const BUCKET = 128;
  const buckets = new Map();
  controlRects.forEach((o, i) => {
    for (let bx = Math.floor((o.x - CONTROL_ROOM) / BUCKET); bx <= Math.floor((o.x + o.w + CONTROL_ROOM) / BUCKET); bx++) {
      for (let by = Math.floor((o.y - CONTROL_ROOM) / BUCKET); by <= Math.floor((o.y + o.h + CONTROL_ROOM) / BUCKET); by++) {
        const key = bx * 65536 + by;
        if (!buckets.has(key)) buckets.set(key, []);
        buckets.get(key).push(i);
      }
    }
  });
  const nearControl = (box, room = CONTROL_ROOM) => {
    for (let bx = Math.floor(box.x / BUCKET); bx <= Math.floor((box.x + box.w) / BUCKET); bx++) {
      for (let by = Math.floor(box.y / BUCKET); by <= Math.floor((box.y + box.h) / BUCKET); by++) {
        const list = buckets.get(bx * 65536 + by);
        if (list) for (const i of list) if (near(box, controlRects[i], room)) return true;
      }
    }
    return false;
  };
  const free = (box) => !nearControl(box) && !placed.some((o) => near(box, o, CHIP_ROOM));
  // The same rooms for the spiral (which keeps CLEARANCE): the obstacles grown by the difference.
  const grow = (r, d) => ({ x: r.x - d, y: r.y - d, w: r.w + 2 * d, h: r.h + 2 * d });
  const roomy = () => [...controlRects.map((r) => grow(r, CONTROL_ROOM - CLEARANCE)), ...placed.map((r) => grow(r, CHIP_ROOM - CLEARANCE))];
  const rectsOf = new Map();
  for (const l of legs) {
    if (!rectsOf.has(l.chip)) rectsOf.set(l.chip, []);
    rectsOf.get(l.chip).push(l.control.control.rect);
  }
  const plateW = board.plate?.w ?? Math.max(0, ...controlRects.map((r) => r.x + r.w));
  const plateH = board.plate?.h ?? Math.max(0, ...controlRects.map((r) => r.y + r.h));
  const done = new Set();
  // Stored positions first (moved off a control or chip they would cover).
  for (const node of nodes) {
    const stored = storedAt(node, positions);
    node.pinned = Boolean(stored);
    if (!stored) continue;
    let at = { x: stored.x, y: stored.y };
    if (!free({ ...at, w: node.w, h: node.h })) at = placeNear(node, at, roomy()) ?? at;
    Object.assign(node, at);
    placed.push(rectOf(node));
    done.add(node.id);
  }
  // ADR 0047, the owner's verdict on 7a62595: each card is a section of the board; its chips (those its
  // controls bind, and those whose flow neighbours mostly are its) lie in it, or in its margin right of the
  // plate at its height when the card has no room; only wires between cards leave a card.
  const neighbours = new Map(nodes.map((n) => [n.id, []]));
  for (const e of edges) {
    neighbours.get(e.from.node)?.push({ id: e.to.node, after: true });
    neighbours.get(e.to.node)?.push({ id: e.from.node, after: false });
  }
  const cardIndex = new Map();
  for (const [id, rects] of rectsOf) {
    const votes = new Map();
    for (const r of rects) {
      const c = cards.indexOf(cardOf(cards, r));
      if (c >= 0) votes.set(c, (votes.get(c) ?? 0) + 1);
    }
    const best = [...votes].sort((a, b) => b[1] - a[1] || a[0] - b[0])[0];
    if (best) cardIndex.set(id, best[0]);
  }
  // The end of the flow (a chain of single links ending at a chip with no output: bus → dc → limiter → out) takes its end's card.
  const srcs = new Map(nodes.map((n) => [n.id, new Set()]));
  const snks = new Map(nodes.map((n) => [n.id, new Set()]));
  for (const e of edges) {
    if (e.from.node === e.to.node) continue;
    srcs.get(e.to.node)?.add(e.from.node);
    snks.get(e.from.node)?.add(e.to.node);
  }
  const chains = [];
  for (const end of nodes) {
    if (end.kind !== 'instance' || snks.get(end.id).size || !srcs.get(end.id).size) continue;
    const chain = [end];
    for (let cur = end; srcs.get(cur.id).size === 1; ) {
      const prev = byId.get([...srcs.get(cur.id)][0]);
      if (!prev || snks.get(prev.id).size !== 1 || chain.includes(prev)) break;
      chain.unshift(prev);
      cur = prev;
    }
    if (chain.length < 3) continue;
    chains.push(chain);
    const c = chain.map((n) => cardIndex.get(n.id)).find((v) => v !== undefined);
    if (c !== undefined) for (const n of chain) if (!cardIndex.has(n.id)) cardIndex.set(n.id, c);
  }
  // Every other chip: the card most of its neighbours have (its sinks' on a tie), in the order of the layers, twice.
  const byRank = [...nodes].sort((a, b) => ranks.get(a.id) - ranks.get(b.id) || nodes.indexOf(a) - nodes.indexOf(b));
  for (let pass = 0; pass < 3; pass++) {
    for (const node of byRank) {
      if (cardIndex.has(node.id)) continue;
      const votes = new Map();
      for (const n of neighbours.get(node.id)) {
        const c = cardIndex.get(n.id);
        if (c !== undefined) votes.set(c, (votes.get(c) ?? 0) + (n.after ? 1.01 : 1));
      }
      const best = [...votes].sort((a, b) => b[1] - a[1] || a[0] - b[0])[0];
      if (best) cardIndex.set(node.id, best[0]);
    }
  }
  // A card's windows: its rectangle, then its margin right of the plate at its height.
  const margin = Math.max(plateW, ...controlRects.map((r) => r.x + r.w)) + PLATE_GAP;
  const windowsOf = (c) => {
    if (c === undefined) return null;
    const card = cards[c];
    return [
      { x: card.x + CARD_PAD, y: card.y + CARD_PAD, w: card.w - 2 * CARD_PAD, h: card.h - 2 * CARD_PAD },
      { x: margin, y: card.y + CARD_PAD, w: MARGIN_W, h: card.h - 2 * CARD_PAD },
      { x: -MARGIN_W - PLATE_GAP, y: card.y + CARD_PAD, w: MARGIN_W, h: card.h - 2 * CARD_PAD },
    ];
  };
  const put = (node, target, sides = 3, minX = -Infinity) => {
    const windows = windowsOf(cardIndex.get(node.id))
      ?.slice(0, sides)
      .map((w) => (w.x >= minX ? w : { ...w, x: minX, w: w.x + w.w - minX }))
      .filter((w) => w.w > 0);
    // In its card if it fits anywhere there; else in its margins beside the plate at its card's height.
    const at = (windows && (placeIn(node, target, windows.slice(0, 1), free) ?? placeIn(node, target, windows.slice(1), free))) ?? placeNear(node, target, roomy()) ?? target;
    Object.assign(node, at);
    placed.push(rectOf(node));
    done.add(node.id);
  };
  // Chips under their controls, those with the most vias first (they need the most room), ties in source order:
  // below every control of their card (its chips in one row), centred under their vias.
  const anchored = nodes.filter((n) => rectsOf.has(n.id) && !done.has(n.id));
  anchored.sort((a, b) => rectsOf.get(b.id).length - rectsOf.get(a.id).length || nodes.indexOf(a) - nodes.indexOf(b));
  for (const node of anchored) {
    const rects = rectsOf.get(node.id);
    const cx = rects.reduce((s, r) => s + r.x + r.w / 2, 0) / rects.length;
    const card = cards[cardIndex.get(node.id)];
    let floor = Math.max(...rects.map((r) => r.y + r.h));
    if (card) for (const r of controlRects) if (cardOf([card], r) && r.y + r.h > floor) floor = r.y + r.h;
    // A chip whose legs gather as ribbons (ADR 0047 phase 5): its connector right under their channel, so the ribbon drops straight in.
    const x = node.legPlan && node.connector ? node.legPlan.x - (node.connector.dx0 + node.connector.dx1) / 2 : cx - node.w / 2;
    put(node, { x, y: floor + combGap(node) });
  }
  // A row's bus (a sequencer's triggers under its voices) keeps its way free: no other chip there.
  for (const row of rowsOf(nodes.filter((n) => done.has(n.id) && rectsOf.has(n.id) && n.kind === 'instance'), edges)) {
    const inRow = new Set(row.map((n) => n.id));
    const left = Math.min(...row.map((n) => n.x));
    for (const src of nodes.filter((n) => done.has(n.id) && !inRow.has(n.id) && n.x + n.w <= left)) {
      const fed = new Set(edges.filter((e) => e.from.node === src.id && inRow.has(e.to.node)).map((e) => e.to.node));
      if (fed.size < 3) continue;
      const nets = edges.filter((e) => e.from.node === src.id && inRow.has(e.to.node)).length;
      const top = Math.min(src.y, ...row.map((n) => n.y));
      const bottom = Math.max(src.y + src.h, ...row.map((n) => n.y + n.h)) + 2 * TRACK + (nets + 2) * TRACK;
      const zones = [
        { x: src.x + src.w, y: top, w: left - src.x - src.w, h: bottom - top },
        { x: src.x, y: Math.max(src.y + src.h, ...row.map((n) => n.y + n.h)), w: Math.max(...row.map((n) => n.x + n.w)) - src.x, h: bottom - Math.max(src.y + src.h, ...row.map((n) => n.y + n.h)) },
      ];
      // A chip already there (placed after the row's) moves out of the way.
      const inWay = nodes.filter((n) => done.has(n.id) && !inRow.has(n.id) && n !== src && !n.pinned && zones.some((z) => near(n, z, 0)));
      for (const n of inWay) {
        const k = placed.findIndex((r) => r.x === n.x && r.y === n.y && r.w === n.w && r.h === n.h);
        if (k >= 0) placed.splice(k, 1);
      }
      placed.push(...zones);
      for (const n of inWay) {
        const rects = rectsOf.get(n.id) ?? [];
        const cx = rects.length ? rects.reduce((sum, r) => sum + r.x + r.w / 2, 0) / rects.length : n.x + n.w / 2;
        put(n, { x: cx - n.w / 2, y: n.y });
      }
    }
  }
  // The others by flow, in the order of the layers: beside what they feed when that is placed, else below what feeds them.
  const rest = byRank.filter((n) => !done.has(n.id));
  // From the end of the flow back first: a chip whose every sink is placed goes just left of them.
  for (const node of [...rest].reverse()) {
    if (done.has(node.id) || chains.some((c) => c.includes(node))) continue;
    const sinks = neighbours.get(node.id).filter((n) => n.after);
    if (!sinks.length || !sinks.every((n) => done.has(n.id))) continue;
    const ns = sinks.map((n) => byId.get(n.id));
    put(node, { x: Math.min(...ns.map((n) => n.x)) - 2 * STUB - CHIP_ROOM - node.w, y: ns.reduce((sum, n) => sum + n.y + n.h / 2, 0) / ns.length - node.h / 2 });
  }
  for (let pass = 0; pass < 2; pass++) {
    for (const node of rest) {
      if (done.has(node.id) || chains.some((c) => c.includes(node))) continue;
      const near1 = neighbours.get(node.id).map((n) => ({ ...n, node: byId.get(n.id) })).filter((n) => done.has(n.id));
      if (!near1.length && pass === 0) continue;
      let at;
      if (near1.length) {
        const cx = near1.reduce((s, n) => s + n.node.x + n.node.w / 2, 0) / near1.length;
        const cy = near1.reduce((s, n) => s + n.node.y + n.node.h / 2, 0) / near1.length;
        const lo = Math.max(-Infinity, ...near1.filter((n) => !n.after).map((n) => n.node.x + n.node.w + 2 * STUB));
        const hi = Math.min(Infinity, ...near1.filter((n) => n.after).map((n) => n.node.x - 2 * STUB - node.w));
        let x = cx - node.w / 2;
        if (Number.isFinite(lo)) x = Math.max(x, lo);
        if (Number.isFinite(hi)) x = Math.min(x, hi);
        const sinks = near1.filter((n) => n.after);
        const sources = near1.filter((n) => !n.after);
        if (sinks.length) at = { x, y: sinks.reduce((s, n) => s + n.node.y + n.node.h / 2, 0) / sinks.length - node.h / 2 };
        else if (sources.length > 1) at = { x: cx - node.w / 2, y: Math.max(...sources.map((n) => n.node.y + n.node.h)) + CHIP_ROOM + 12 * TRACK };
        else at = { x, y: cy - node.h / 2 };
      } else at = { x: margin, y: plateH / 2 };
      put(node, at);
    }
  }
  // The chains: one row, left to right, from their first placed control chip's place (in their card, else beside the plate).
  for (const chain of chains) {
    const anchoredIn = chain.filter((n) => done.has(n.id));
    for (let k = placed.length - 1; k >= 0; k--) {
      if (chain.some((n) => done.has(n.id) && n.x === placed[k].x && n.y === placed[k].y && n.w === placed[k].w && n.h === placed[k].h)) placed.splice(k, 1);
    }
    const card = cards[cardIndex.get(chain[0].id)];
    // In its card where its controls' chips are, else beside the plate on the right: never left of it (the flow runs right).
    const inCard = anchoredIn.filter((n) => n.x >= 0 && n.x + n.w <= plateW);
    let x = inCard.length ? Math.min(...inCard.map((n) => n.x)) : margin;
    const y = anchoredIn.length ? Math.max(...anchoredIn.map((n) => n.y)) : card ? card.y + CARD_PAD : plateH;
    let minX = -Infinity;
    for (const node of chain) {
      put(node, { x, y }, 2, minX);
      x = node.x + node.w + CHIP_ROOM + 2 * STUB;
      minX = x - 2 * STUB;
    }
  }
  // The board's sections: each card with what lies in it (ADR 0047: drawn on the Board, its schematic inside).
  const sections = cards.map((card, c) => {
    let [x0, y0, x1, y1] = [card.x, card.y, card.x + card.w, card.y + card.h];
    for (const node of nodes) {
      if (cardIndex.get(node.id) !== c) continue;
      x0 = Math.min(x0, node.x - SECTION_PAD);
      y0 = Math.min(y0, node.y - SECTION_PAD);
      x1 = Math.max(x1, node.x + node.w + SECTION_PAD);
      y1 = Math.max(y1, node.y + node.h + SECTION_PAD);
    }
    return { x: x0, y: y0, w: x1 - x0, h: y1 - y0, title: card.title ?? '', card: { x: card.x, y: card.y, w: card.w, h: card.h } };
  });
  for (const node of nodes) node.layer = ranks.get(node.id);
  // Each chip's side pins in the order of where their other ends lie (twice: the other ends move too).
  for (let pass = 0; pass < 2; pass++) {
    for (const node of nodes) {
      if (node.kind !== 'instance' || node.groups || node.slot || node.face) continue;
      const key = (side, p) => {
        const ends = edges
          .filter((e) => (side === 'ins' ? e.to.node === node.id && e.to.port === p.name : e.from.node === node.id && e.from.port === p.name))
          .map((e) => (side === 'ins' ? anchor(byId.get(e.from.node), e.from.port, true) : anchor(byId.get(e.to.node), e.to.port, false)));
        // Outputs by how far right their ends lie (the nearest on top: the farther run deeper), then by height; inputs by their sources' height.
        return ends.length ? ends.reduce((s, q) => s + (side === 'outs' ? Math.round(q.x / 64) * 1e4 + q.y : q.y + q.x * 0.01), 0) / ends.length : Infinity;
      };
      for (const side of ['ins', 'outs']) {
        const top = node[side].filter((p) => side === 'ins' && node.topOrder?.has(p.name));
        const rest = node[side].filter((p) => !top.includes(p));
        const keyed = rest.map((p, i) => ({ p, i, k: key(side, p) }));
        keyed.sort((a, b) => a.k - b.k || a.i - b.i);
        node[side] = [...keyed.map((k) => k.p), ...top];
      }
    }
  }
  for (const c of panel) {
    nodes.push(c);
    byId.set(c.id, c);
  }
  for (const node of nodes) {
    node.ins = node.ins.map((p) => ({ ...p, ...anchor(node, p.name, false) }));
    node.outs = node.outs.map((p) => ({ ...p, ...anchor(node, p.name, true) }));
  }
  const bottom = levelBottom(nodes);
  // A source feeding GLOBAL_FANOUT chips or more (the transport's clock): its nets are global, drawn as labels.
  const fed = new Map();
  const hasInput = new Set(edges.map((e) => e.to.node));
  for (const e of edges) {
    if (!fed.has(e.from.node)) fed.set(e.from.node, new Set());
    fed.get(e.from.node).add(e.to.node);
  }
  const nets = new Map();
  for (const e of edges) nets.set(`${e.from.node}\n${e.from.port}`, (nets.get(`${e.from.node}\n${e.from.port}`) ?? 0) + 1);
  // ADR 0047 phase 4–5: a fan-out and a global net are wires as any other (routed last, the longest), drawn as ribbons where they run together.
  const late = (e) => {
    const net = `${e.from.node}\n${e.from.port}`;
    return nets.get(net) >= NET_DESTS || (!hasInput.has(e.from.node) && (fed.get(e.from.node)?.size ?? 0) >= GLOBAL_FANOUT);
  };
  const sectionOf = (id) => (cardIndex.has(id) ? sections[cardIndex.get(id)] : null);
  // The maze over everything: chips, controls, pads; every pin's approach its own.
  const chips = nodes.filter((n) => n.kind !== 'control');
  const all = [...chips.map(({ id, x, y, w, h }) => ({ id, x, y, w, h })), ...controlRects.map((r, k) => ({ id: `@plate:${k}`, ...r })), ...panel.map(({ id, x, y, w, h }) => ({ id, x, y, w, h }))];
  const pinsAll = nodes.flatMap((n) => [...n.ins.map((p) => ({ x: p.x, y: p.y, side: p.side ?? 'left' })), ...n.outs.map((p) => ({ x: p.x, y: p.y, side: p.side ?? 'right' }))]);
  const xsAll = all.flatMap((b) => [b.x, b.x + b.w]);
  const ysAll = all.flatMap((b) => [b.y, b.y + b.h]);
  const bounds = { x0: least(xsAll, 0) - MAZE_MARGIN, x1: most(xsAll, 0) + MAZE_MARGIN, y0: least(ysAll, 0) - MAZE_MARGIN, y1: most(ysAll, 0) + MAZE_MARGIN };
  const pinOf = (node, port, out) => (out ? node.outs : node.ins).find((p) => p.name === port);
  const routeOf = new Map();
  // ADR 0047 phase 5: a chip's legs as ribbons (`legPlan`): down from each via to its row's ribbon, along it to the channel,
  // down the channel to the chip's comb, along it to above the pin and in. Where a way would cross a control or a chip
  // (the chip placed elsewhere), the chip's legs are the maze's as before.
  const planned = [];
  for (const chip of nodes) {
    const plan = chip.legPlan;
    if (!plan || !chip.connector) continue;
    const yc = chip.y - combDepth(chip.connector.count);
    if (yc <= plan.floor + PU) continue;
    const mine = legs.map((l, i) => ({ l, i })).filter(({ l }) => l.writes && l.chip === chip.id);
    const rowOf = new Map(plan.rows.flatMap((r) => r.legs.map((l) => [l, r.y])));
    const routes = [];
    let ok = true;
    for (const { l, i } of mine) {
      const a = pinOf(byId.get(l.from.node), l.from.port, true);
      const b = pinOf(chip, l.to.port, false);
      const yr = rowOf.get(l);
      if (!a || !b || yr === undefined) {
        ok = false;
        break;
      }
      const corners = simplify([a, { x: a.x, y: yr }, { x: plan.x, y: yr }, { x: plan.x, y: yc }, { x: b.x, y: yc }, b]);
      // Clear of every control but its own, every chip and pad but its ends.
      const ownRect = l.control.control.rect;
      const same = (r) => r.x === ownRect.x && r.y === ownRect.y && r.w === ownRect.w && r.h === ownRect.h;
      const others = [...controlRects.filter((r) => !same(r)), ...nodes.filter((n) => n.w > 0 && n.h > 0 && n.id !== chip.id && n.id !== l.from.node)];
      for (let k = 1; k < corners.length && ok; k++) {
        const [p, q] = [corners[k - 1], corners[k]];
        const seg = { x: Math.min(p.x, q.x) - 1, y: Math.min(p.y, q.y) - 1, w: Math.abs(q.x - p.x) + 2, h: Math.abs(q.y - p.y) + 2 };
        if (others.some((o) => near(seg, o, 0))) ok = false;
      }
      routes.push({ i, l, corners });
    }
    if (!ok) continue;
    for (const r of routes) {
      routeOf.set(`leg${r.i}`, r.corners);
      for (let k = 1; k < r.corners.length; k++) planned.push(Object.assign([r.corners[k - 1], r.corners[k]], { net: `leg:${r.l.control.id}:${r.l.pin.name}` }));
    }
  }
  const maze = new Maze(all, [], planned, bounds, pinsAll);
  const labels = [];
  const wires = [];
  // The legs first (the combs: short, under their own controls), chip by chip, each chip's in its pins' order.
  const legOrder = legs.map((l, i) => ({ l, i }));
  legOrder.sort((p, q) => nodes.indexOf(byId.get(p.l.chip)) - nodes.indexOf(byId.get(q.l.chip)) || (byId.get(p.l.chip).topOrder?.get(p.l.pin.port) ?? 0) - (byId.get(q.l.chip).topOrder?.get(q.l.pin.port) ?? 0) || p.i - q.i);
  for (const { l, i } of legOrder) {
    if (routeOf.has(`leg${i}`)) continue;
    const a = pinOf(byId.get(l.from.node), l.from.port, true);
    const b = pinOf(byId.get(l.to.node), l.to.port, false);
    const own = [l.control.control.rect, rectOf(l.control)];
    const share = l.writes ? edges.filter((e) => e.to.node === l.chip && e.to.port === l.pin.port).map((e) => `${e.from.node}\n${e.from.port}`) : [`${l.chip}\n${l.pin.port}`];
    routeOf.set(`leg${i}`, maze.route(a, b, `leg:${l.control.id}:${l.pin.name}`, { bus: `bus:${l.chip}`, own, share, from: a.side ?? 'right', into: b.side ?? 'left', within: sectionOf(l.chip) }));
  }
  // Rows: three or more chips of vias side by side (a drum machine's voices).
  const rows = rowsOf(nodes.filter((n) => n.kind === 'instance' && rectsOf.has(n.id)), edges);
  // The rows' buses (ADR 0047, the coordinator's polish): a sequencer's triggers into a row, the row's outputs into its mixers, ordered so neither crosses itself.
  for (const [i, corners] of rowBuses(rows, edges, byId, all)) {
    routeOf.set(`edge${i}`, corners);
    const e = edges[i];
    const id = maze.netId(`${e.from.node}\n${e.from.port}`);
    for (let k = 1; k < corners.length; k++) maze.takeSegment(corners[k - 1], corners[k], id);
  }
  // Then the chips' wires, shortest first; a fan-out or global net as labels.
  const order = edges.map((e, i) => {
    const a = pinOf(byId.get(e.from.node), e.from.port, true);
    const b = pinOf(byId.get(e.to.node), e.to.port, false);
    return { e, i, a, b, d: Math.abs(a.x - b.x) + Math.abs(a.y - b.y) };
  });
  const labelled = () => false;
  order.sort((p, q) => late(p.e) - late(q.e) || p.d - q.d || p.i - q.i);
  for (const { e, i, a, b } of order) {
    if (labelled(e) || routeOf.has(`edge${i}`)) continue;
    // The legs at its own pins (a meter reading its source, a control setting its target) it may join there.
    const share = legs.filter((l) => (!l.writes && l.chip === e.from.node && l.pin.port === e.from.port) || (l.writes && l.chip === e.to.node && l.pin.port === e.to.port)).map((l) => `leg:${l.control.id}:${l.pin.name}`);
    // A wire inside one card stays in its section; only a wire between cards leaves one.
    const within = cardIndex.get(e.from.node) === cardIndex.get(e.to.node) ? sectionOf(e.from.node) : null;
    routeOf.set(`edge${i}`, maze.route(a, b, `${e.from.node}\n${e.from.port}`, { from: a.side ?? 'right', into: b.side ?? 'left', share, within }));
  }
  const sourced = new Set();
  const labelFor = (id, net, text, a, b, intoSide, outSide) => {
    const into = { left: [-LABEL_STUB, 0], top: [0, -LABEL_STUB], bottom: [0, LABEL_STUB], right: [LABEL_STUB, 0] }[intoSide];
    const at = { x: b.x + into[0], y: b.y + into[1] };
    labels.push({ net, text: `◂ ${text}`, side: 'in', at, corners: [at, b], wire: id });
    if (!sourced.has(net)) {
      sourced.add(net);
      const out = { left: [-LABEL_STUB, 0], top: [0, -LABEL_STUB], bottom: [0, LABEL_STUB], right: [LABEL_STUB, 0] }[outSide];
      const end = { x: a.x + out[0], y: a.y + out[1] };
      labels.push({ net, text: `▸ ${text}`, side: 'out', at: end, corners: [a, end], wire: id });
    }
    return [at, b];
  };
  edges.forEach((e, i) => {
    const a = pinOf(byId.get(e.from.node), e.from.port, true);
    const b = pinOf(byId.get(e.to.node), e.to.port, false);
    const corners = routeOf.get(`edge${i}`) ?? null;
    const net = `${e.from.node}\n${e.from.port}`;
    const r = corners ? { corners, labelled: false } : { corners: labelFor(i, net, String(e.written?.from ?? `${e.from.node}.${e.from.port}`).replace(/^\//, ''), a, b, b.side ?? 'left', a.side ?? 'right'), labelled: true, whole: zCorners(a, b) };
    wires.push(boardWire(i, e, { feedback: back.has(i), lane: 0, under: null, a, b }, r));
  });
  legs.forEach((l, k) => {
    const id = edges.length + k;
    const a = pinOf(byId.get(l.from.node), l.from.port, true);
    const b = pinOf(byId.get(l.to.node), l.to.port, false);
    const e = { from: l.from, to: l.to, kind: 'binding', shape: l.pin.shape, converters: [], scale: null, label: `${l.control.name} ⇢ ${l.pin.address}`, written: { from: `${l.control.id}.${l.pin.name}`, to: l.pin.address, binding: true } };
    const corners = routeOf.get(`leg${k}`) ?? null;
    const r = corners ? { corners, labelled: false } : { corners: labelFor(id, `leg:${l.control.id}:${l.pin.name}`, l.control.name, a, b, b.side ?? 'left', a.side ?? 'right'), labelled: true, whole: zCorners(a, b) };
    wires.push(boardWire(id, e, { feedback: false, lane: 0, under: null, a, b }, r));
  });
  return { wires, labels, bottom, sections };
}
