// The schematic's layout (M2.9-1, ADR 0026 §3): a layered drawing of one
// graph level (the top level, or a composite's inside, as `graph` gives
// it), left to right by signal flow. Feedback connections (back edges of a
// depth-first search in source order) are reversed for layering and drawn
// back around below; layers come from the longest path, and each layer is
// ordered by a few barycentre sweeps. A node with a stored position keeps it,
// and the others move down until they overlap nothing. Deterministic: the
// result depends on the arrays' order (source order) and never on an
// object's key order. Wires are smooth curves (ui/lib/schematic-wire.js);
// `movedWires` gives them again for a box being dragged. No DOM.
//
// ui/lib/schematic-layout/ holds the steps: the graph of a level, a composite’s die, the board of flowing ranks, the plate, and what finishes a board.

import { wireGeometry } from './schematic-wire.js';
import { controlEdges, controlNodes, controlPads, VIA_ROW, VIA_W } from './schematic-controls.js';
import { frameFace, placeFace } from './schematic-face.js';
import { anchor, backEdges, edgesOf, footprint, laneY, layers, least, most, NO_PAD, nodesOf, order, overlaps, pinOffset } from './schematic-layout/graph.js';
import { GAP_X, GAP_Y, HEADER, MIN_WIDTH } from './schematic-layout/sizes.js';
import { dieFrame, legsOf, shapePackage, storedAt } from './schematic-layout/die.js';
import { levelBottom } from './schematic-layout/drag.js';
import { plateBoard } from './schematic-layout/plate.js';
import { finishBoard } from './schematic-layout/finish.js';
import { flowBoard } from './schematic-layout/flow.js';

export { addPinAt, insideKey, shapeName, laneY, resetInverse } from './schematic-layout/graph.js';
export { HEADER, ROW, PAD, CHAR, MIN_WIDTH, GAP_X, GAP_Y, LANE, INPUTS, OUTPUTS, TOP_PITCH, TOP_PAD } from './schematic-layout/sizes.js';
export { dieArea, dieLink, PACKAGE_AREA, PACKAGE_PITCH, shapePackage, CONNECTOR_MIN, CONNECTOR_PITCH, PARAMS, DIE_MARGIN, LEG_LANE, PLATE_GAP, GLOBAL_FANOUT } from './schematic-layout/die.js';
export { boardRibbons, boardMeasures, COMB, combDepth, mazeNet } from './schematic-layout/finish.js';
export { COMB_GAP, CONTROL_ROOM, CHIP_ROOM } from './schematic-layout/legs.js';
export { dragPosition, levelBottom, movedWires, routed } from './schematic-layout/drag.js';

/**
 * The layout of `level` with the stored `positions` (`{instance: {x, y}}`)
 * of its instances: `{nodes, wires, bounds}`. Nodes carry their box (`x`,
 * `y`, `w`, `h`), `layer`, `pinned` and their pins (`ins` left, `outs`
 * right, each with its `x`, `y`); wires their `curve` and its polyline
 * `points` (ui/lib/schematic-wire.js), `shape`, `converters`, `dashed` (a
 * converter changes the rate), `feedback` and, for a feedback wire, its
 * `lane` below `bottom` (the lowest box's bottom edge).
 */
export function layout(level, positions = {}, { factsOf = null, controls = null, faces = null, faceSize = null, board = null } = {}) {
  // ADR 0047 §5–6: the board (the top level under the plate): vias, anchored and layered chips, orthogonal wiring.
  if (board) return boardLevel(level, positions, { factsOf, controls, faces, faceSize, board });
  const nodes = nodesOf(level ?? {}, factsOf);
  const byId = new Map(nodes.map((n) => [n.id, n]));
  // A slot box with a part shows it, its face, under its title (ui/lib/schematic-face.js): the box grows to hold it.
  for (const node of nodes) {
    const face = node.kind === 'instance' ? faces?.boxes?.get(node.name) : null;
    if (face) placeFace(node, face, faceSize?.(face) ?? null);
  }
  const edges = edgesOf(level ?? {}, byId);
  const back = backEdges(nodes, edges);
  const layer = layers(nodes, edges, back);
  const rows = order(nodes, edges, layer);
  // A panel's controls (ui/lib/schematic-controls.js): placed beside their hosts, which keep room for them.
  // A slot's part's controls on its interface are its face's, not nodes (2026-10-30).
  const panel = controls?.length ? controlNodes(controls.filter((c) => !c.part), byId, pinOffset) : [];
  const pads = controlPads(panel, byId);
  let x = 0;
  for (const row of rows) {
    let y = 0;
    let left = 0;
    for (const id of row) left = Math.max(left, (pads.get(id) ?? NO_PAD).left);
    let width = 0;
    for (const id of row) {
      const node = byId.get(id);
      const pad = pads.get(id) ?? NO_PAD;
      node.layer = layer.get(id);
      node.x = x + left;
      node.y = y + pad.top;
      y += node.h + pad.top + pad.bottom + GAP_Y;
      width = Math.max(width, node.w + pad.right);
    }
    x += left + width + GAP_X;
  }
  // Stored positions first, then every other node, in layer order, moved
  // down past whatever it overlaps.
  const placed = [];
  for (const node of nodes) {
    const stored = storedAt(node, positions);
    node.pinned = Boolean(stored);
    if (node.pinned) {
      node.x = stored.x;
      node.y = stored.y;
      placed.push(node);
    }
  }
  for (const row of rows) {
    for (const id of row) {
      const node = byId.get(id);
      if (node.pinned) continue;
      for (let moved = true; moved; ) {
        moved = false;
        for (const other of placed) {
          const a = footprint(node, pads);
          const b = footprint(other, pads);
          if (overlaps(a, b)) {
            node.y = b.y + b.h + GAP_Y + (node.y - a.y);
            moved = true;
          }
        }
      }
      placed.push(node);
    }
  }
  for (const control of panel) {
    const host = byId.get(control.host);
    control.x = host.x + control.dx;
    control.y = host.y + control.dy;
    control.layer = host.layer;
    control.pinned = host.pinned;
    nodes.push(control);
    byId.set(control.id, control);
  }
  for (const node of nodes) {
    node.ins = node.ins.map((p) => ({ ...p, ...anchor(node, p.name, false) }));
    node.outs = node.outs.map((p) => ({ ...p, ...anchor(node, p.name, true) }));
  }
  const bottom = levelBottom(nodes);
  let lane = 0;
  const all = panel.length ? controlEdges(edges, panel) : edges;
  const wires = all.map((e, i) => {
    const a = anchor(byId.get(e.from.node), e.from.port, true);
    const b = anchor(byId.get(e.to.node), e.to.port, false);
    const feedback = back.has(i) || b.x <= a.x;
    if (feedback) lane += 1;
    const under = feedback ? laneY(bottom, lane) : null;
    const { curve, points, box } = wireGeometry(a, b, { feedback, under });
    return {
      id: i,
      from: e.from,
      to: e.to,
      written: e.written,
      kind: e.kind,
      shape: e.shape,
      converters: e.converters,
      scale: e.scale,
      dashed: e.converters.length > 0,
      feedback,
      reversed: back.has(i),
      label: e.label,
      // Drawn into a panel control's input (ui/lib/schematic-controls.js): the endpoint as written.
      ...(e.target ? { target: e.target } : {}),
      lane: feedback ? lane : 0,
      under,
      curve,
      points,
      box,
    };
  });
  // A pin knows whether a wire of this level reaches it (drawn filled).
  // By side: a panel control's input and output have the same name.
  const ends = { outs: new Set(all.map((e) => `${e.from.node}\n${e.from.port}`)), ins: new Set(all.map((e) => `${e.to.node}\n${e.to.port}`)) };
  for (const node of nodes) {
    for (const side of ['ins', 'outs']) node[side] = node[side].map((p) => ({ ...p, connected: ends[side].has(`${node.id}\n${p.name}`) }));
  }
  // A wire's extent is its curve's box (a short one swings out past its pins).
  const xs = [...nodes.flatMap((n) => [n.x, n.x + n.w]), ...wires.flatMap((w) => [w.box.x0, w.box.x1])];
  const ys = [...nodes.flatMap((n) => [n.y, n.y + n.h]), ...wires.flatMap((w) => [w.box.y0, w.box.y1])];
  // Loops, not Math.min(...xs): a large project's points exceed an
  // engine's argument limit.
  // A slot's inside, opened, has the slot's face at its top, above its nodes (the frame's "panel header", 2026-10-30).
  const face = faces?.frame ? frameFace(faces.frame, faceSize?.(faces.frame) ?? null, { x0: least(xs, Infinity), x1: most(xs, -Infinity), y0: least(ys, Infinity) }) : null;
  if (face) {
    xs.push(face.x, face.x + face.w);
    ys.push(face.y, face.y + face.h);
  }
  const [x0, x1, y0, y1] = [least(xs, Infinity), most(xs, -Infinity), least(ys, Infinity), most(ys, -Infinity)];
  const bounds = xs.length ? { x: x0, y: y0, w: x1 - x0, h: y1 - y0 } : { x: 0, y: 0, w: MIN_WIDTH, h: HEADER };
  return { nodes, wires, bounds, bottom, face };
}

/**
 * The board (ADR 0047 §5–6, after the owner's verdict of 2026-10-30: one
 * arrangement, beautiful and clear): level `level` (the top level) with
 * `board` (`{vias, obstacles, plate}`: `vias` a Map of a panel control's
 * index → its rectangle on the plate in layout units, whole plate units;
 * `obstacles` every control's rectangle; `plate` the plate's `{w, h}` or
 * null). Every chip is laid out by the layered layout, the signal flowing
 * left to right in columns right of the plate; a chip its vias bind wants
 * the height of their middle, so it lies in the row of its controls, in
 * flow order. Each via is a small pad at its control's middle. Wires
 * between chips run in the channels between the columns (`routeWires`),
 * the vias' legs through the gutters between the plate's controls and the
 * channels (`Maze`), never under a control or a chip; only a net with
 * NET_DESTS destinations or more, a global net and a wire that finds no
 * way are labels. A stored position wins, moved off a control or chip it
 * would cover. The result has the shape `layout` gives, each wire `orth`
 * with its `ends`, and `board`: `{labels, metrics, plate, crossings}`.
 */
function boardLevel(level, positions, { factsOf, controls, faces, faceSize, board }) {
  const nodes = nodesOf(level ?? {}, factsOf);
  const byId = new Map(nodes.map((n) => [n.id, n]));
  for (const node of nodes) {
    const face = node.kind === 'instance' ? faces?.boxes?.get(node.name) : null;
    if (face) placeFace(node, face, faceSize?.(face) ?? null);
  }
  const all0 = edgesOf(level ?? {}, byId);
  // A die (ADR 0047 §8, the coordinator's design after 63bbc55): its parameters a strip on its top edge, its
  // inputs and outputs zero-wide columns at its left and right edges (`dieFrame`).
  const die = board.die ? dieFrame(level ?? {}, nodes, byId, all0) : null;
  const edges = die ? all0.filter((e) => !die.edges.includes(e)) : all0;
  const back = backEdges(nodes, edges);
  const ranks = layers(nodes, edges, back);
  const vias = board.vias instanceof Map ? board.vias : new Map();
  // The vias: a small pad at its control's middle; the control's whole rectangle stays an obstacle.
  const panel = (controls?.length ? controlNodes(controls.filter((c) => !c.part), byId, pinOffset) : []).filter((c) => vias.has(c.control.index));
  for (const c of panel) {
    const v = vias.get(c.control.index);
    const rows = Math.max(1, c.ins.length, c.outs.length);
    c.w = Math.max(VIA_W, VIA_ROW * rows + 8);
    c.h = 12;
    c.x = Math.round(v.x + v.w / 2 - c.w / 2);
    c.y = Math.round(v.y + v.h / 2 - c.h / 2);
    c.control = { ...c.control, rect: v };
    c.via = true;
    c.pinned = true;
    c.layer = null;
  }
  const controlRects = [...(board.obstacles ?? []), ...panel.map((c) => c.control.rect)];
  const legs = legsOf(panel, byId);
  // ADR 0047 §7–8: a chip with an inside (`board.dieOf`, its die) is a package of its die's shape, its pins its die's.
  const widen = () => {
    for (const node of nodes) {
      const die = node.composite && node.kind === 'instance' ? (board.dieOf?.(node) ?? null) : null;
      if (die) shapePackage(node, die);
    }
  };
  // Over a plate: the chips under their controls (the coordinator's design after the owner's verdict).
  if (panel.length) {
    const { wires, labels, bottom, sections } = plateBoard({ nodes, byId, edges, back, ranks, panel, legs, controlRects, board, positions, factsOf, widen });
    const done = finishBoard(nodes, wires, labels, bottom, board, 0, { obstacles: controlRects });
    done.board.sections = sections;
    return done;
  }
  return flowBoard({ nodes, byId, edges, back, die, controlRects, board, positions, factsOf, widen });
}
