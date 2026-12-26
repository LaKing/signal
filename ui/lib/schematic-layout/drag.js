// A board while a box is dragged.

import { wireGeometry } from '../schematic-wire.js';
import { stretchCorners } from '../board-stretch.js';
import { orthGeometry, zCorners } from '../board-route.js';
import { laneY } from './graph.js';

/**
 * Where a box at `node` (`{x, y}`) goes when dragged by `travel` screen
 * pixels at scale `k`: in whole layout units, as `schematic.move` stores it.
 */
export function dragPosition(node, travel, k) {
  return { x: Math.round(node.x + travel.x / k), y: Math.round(node.y + travel.y / k) };
}

/**
 * The lowest box's bottom edge (never above 0), with node `id`, if given,
 * at `to` (or, `id` a Map, each node it holds at its position): what
 * feedback lanes run below, in `layout` and in a drag alike.
 */
export function levelBottom(nodes, id = null, to = null) {
  const moves = id instanceof Map ? id : new Map(id === null ? [] : [[id, to]]);
  let bottom = 0;
  for (const n of nodes) {
    const y = (moves.get(n.id)?.y ?? n.y) + n.h;
    if (y > bottom) bottom = y;
  }
  return bottom;
}

/**
 * The wires of `drawn` (a `layout`) that change while its node `id` is
 * dragged to `to` (`{x, y}`, its box's corner), every other node staying
 * where it is: `[{wire, a, b, feedback, under, key}]`, each routed as
 * `layout` would route it with the node stored there (`routed` gives its
 * geometry; `key` is the same string for the same route). The wires
 * attached to the node (in or out), and the feedback wires whose lane's y
 * moves (the lowest box moved, or a wire attached became or stopped being
 * feedback). Released there, the next layout draws exactly these, unless
 * the node now overlaps one that is not stored (see docs/ui-controls.md
 * "Schematic"). `id` may instead be a Map of node id → `{x, y}` (and `to`
 * left out): a group dragged together, every node of it at its position.
 */
export function movedWires(drawn, id, to) {
  const asked = id instanceof Map ? id : new Map([[id, to]]);
  const moves = new Map();
  for (const node of drawn.nodes) {
    const at = asked.get(node.id);
    if (at) moves.set(node.id, { dx: at.x - node.x, dy: at.y - node.y, at });
  }
  if (!moves.size) return [];
  const bottom = levelBottom(drawn.nodes, new Map([...moves].map(([key, m]) => [key, m.at])));
  const shift = (p, node) => {
    const m = moves.get(node);
    return m ? { x: p.x + m.dx, y: p.y + m.dy } : p;
  };
  const changed = [];
  let lane = 0;
  for (const wire of drawn.wires) {
    const attached = moves.has(wire.from.node) || moves.has(wire.to.node);
    // ADR 0047 phase 4: a board's wire is no feedback loop of the curved layout's lanes: one not attached stays as it is
    // (the owner: "only the moved element's own wires may change"); one attached keeps its route, stretched at its moved end.
    if (wire.orth) {
      if (!attached) continue;
      const da = moves.get(wire.from.node) ?? null;
      const db = moves.get(wire.to.node) ?? null;
      const corners = stretchCorners(wire.corners, da, db);
      const a = corners[0];
      const b = corners.at(-1);
      changed.push({ wire, a, b, feedback: false, under: null, orth: true, corners, key: `${a.x},${a.y},${b.x},${b.y}` });
      continue;
    }
    const a = shift(wire.ends?.a ?? wire.curve.start, wire.from.node);
    const b = shift(wire.ends?.b ?? wire.curve.segs.at(-1).to, wire.to.node);
    const feedback = wire.reversed || b.x <= a.x;
    if (feedback) lane += 1;
    const under = feedback ? laneY(bottom, lane) : null;
    if (!attached && under === wire.under) continue;
    changed.push({ wire, a, b, feedback, under, orth: Boolean(wire.orth), key: `${a.x},${a.y},${b.x},${b.y},${under}` });
  }
  return changed;
}

/** The geometry of a route `movedWires` gives: `{curve, points, box}`. */
export function routed(route, corner = undefined) {
  // A board's wire (ADR 0047 §6, phase 4) follows a dragged box with its route stretched (`stretchCorners`); the release reroutes only it.
  if (route.orth) return orthGeometry(route.corners ?? zCorners(route.a, route.b, { feedback: route.feedback, under: route.under ?? 0 }), corner);
  return wireGeometry(route.a, route.b, { feedback: route.feedback, under: route.under ?? 0 });
}
