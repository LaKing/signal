// A board whose boxes flow in ranks, left to right.

import { balance, CLEARANCE, near, placeNear, STUB, sugiyama, TRACK } from '../board-layout.js';
import { bandOrder, channelWidth, planChannels, resolve, trackX } from '../board-channels.js';
import { Maze, STEP } from '../board-maze.js';
import { routeWires, simplify, zCorners } from '../board-route.js';
import { CONNECTOR_MIN, CONNECTOR_PAD, CONNECTOR_PITCH, DIE_MARGIN, DIE_STATES, LEG_LANE, orderPins, PARAM_GAP, PARAMS, pinFraction, PLATE_GAP, rectOf, settle, storedAt } from './die.js';
import { anchor, laneY, layers, pinOffset } from './graph.js';
import { GAP_Y, HEADER, INPUTS, OUTPUTS, TOP_PAD, TOP_PITCH } from './sizes.js';
import { boardWire, combDepth, finishBoard } from './finish.js';
import { levelBottom } from './drag.js';

/**
 * A board laid out by flow (ADR 0047 §6; the note "Layered placement and
 * channel routing", 2026-10-31): a die, or a top level without vias. Its
 * chips in flow columns (`sugiyama`: longest path with a frame's inputs in
 * column 0, feedback reversed for the layering only, median sweeps with
 * transposes, coordinates keeping long edges straight); a chip stored in
 * `ui/schematic.toml` stays exactly where it is and the others keep clear
 * of it, pushed down their column (or, past it, to the nearest free spot);
 * every wire planned in the columns' terms (`planChannels`,
 * ui/lib/board-channels.js) and each channel as wide as its tracks need; a
 * plan that meets a box or another wire is routed as before (the channel
 * router, then the maze). A die's frame: its inputs on its left edge, each
 * as near the height of the pin it feeds first as order and room allow,
 * its outputs on its right, its parameters on a strip along its top edge
 * (a connector of four or more), dropping along a band under the strip.
 */
export function flowBoard({ nodes, byId, edges, back, die, controlRects, board, positions, factsOf, widen }) {
  let plateRight = board.plate?.w ?? 0;
  for (const r of controlRects) plateRight = Math.max(plateRight, r.x + r.w);
  widen();
  const plateArea = Boolean(board.plate || controlRects.length);
  const x0 = plateArea ? plateRight + PLATE_GAP : 0;
  const ranks = layers(nodes, edges, back, true);
  const sEdges = [];
  edges.forEach((e, i) => {
    if (e.from.node === e.to.node) return;
    const reversed = back.has(i);
    const [u, uPort, uOut, v, vPort, vOut] = reversed ? [e.to.node, e.to.port, false, e.from.node, e.from.port, true] : [e.from.node, e.from.port, true, e.to.node, e.to.port, false];
    const un = byId.get(u);
    const vn = byId.get(v);
    sEdges.push({ key: i, from: u, to: v, net: `${e.from.node}\n${e.from.port}`, fromFrac: pinFraction(un, uPort, uOut), toFrac: pinFraction(vn, vPort, vOut), fromOff: pinOffset(un, uPort, uOut), toOff: pinOffset(vn, vPort, vOut) });
  });
  let layer = new Map(nodes.map((n) => [n.id, ranks.get(n.id)]));
  layer = balance(
    nodes.map((n) => n.id),
    sEdges,
    layer,
    (id) => byId.get(id).kind !== 'instance',
  );
  const kept = [...new Set(layer.values())].sort((a, b) => a - b);
  const renumber = new Map(kept.map((l, i) => [l, i]));
  for (const [id, l] of layer) layer.set(id, renumber.get(l));
  if (die && layer.has(OUTPUTS)) {
    const last = Math.max(...layer.values());
    if (!sEdges.some((e) => e.from === OUTPUTS)) layer.set(OUTPUTS, [...layer].some(([id, l]) => l === last && id !== OUTPUTS) ? last + 1 : last);
  }
  // A chip whose top pins the strip sets keeps room above it for their horizontals (used when it is not the top of its column).
  const above = new Map();
  for (const n of nodes) if (n.topOrder?.size) above.set(n.id, n.topOrder.size * TRACK);
  const pull = new Map([...above].map(([id, room]) => [id, room / TRACK]));
  const lay = sugiyama(nodes, sEdges, layer, { above, pull });
  // A level with nothing on it (an empty slot's die) is one empty column.
  if (!lay.rows.length) lay.rows.push([]);
  const count = lay.rows.length;
  // Stored chips stay exactly where they are; the others at their columns' places.
  for (const node of nodes) {
    node.layer = layer.get(node.id);
    const stored = storedAt(node, positions);
    node.pinned = Boolean(stored);
    if (stored) {
      node.x = stored.x;
      node.y = stored.y;
    } else {
      node.x = x0 + lay.x.get(node.id);
      node.y = lay.y.get(node.id);
    }
  }
  const real = (n) => n && !n.edge && n.w > 0;
  const fixed = [...controlRects, ...nodes.filter((n) => n.pinned).map(rectOf)];
  // Down its column past a stored chip or a control it would cover, the column's order kept (x as laid out so far).
  const pushDown = () => {
    if (!fixed.length) return;
    for (const row of lay.rows) {
      let floor = -Infinity;
      for (const id of row) {
        const node = byId.get(id);
        if (!node || node.pinned || !real(node)) continue;
        let y = Math.max(node.y, floor);
        for (let guard = 0; guard < 64; guard++) {
          const at = { x: node.x, y, w: Math.max(node.w, 1), h: Math.max(node.h, 1) };
          const hit = fixed.find((o) => near(at, o, CLEARANCE));
          if (!hit) break;
          y = hit.y + hit.h + CLEARANCE + GAP_Y;
        }
        node.y = y;
        floor = y + node.h + GAP_Y;
      }
    }
  };
  pushDown();
  orderPins(nodes, byId, edges, [], factsOf);
  // Everything the columns hold, dummies' corridors included: the top and bottom of the drawing.
  let yTop = Infinity;
  let yBot = -Infinity;
  for (const n of nodes) {
    if (!real(n)) continue;
    yTop = Math.min(yTop, n.y);
    yBot = Math.max(yBot, n.y + n.h);
  }
  for (const chain of lay.chains.values()) {
    for (const d of chain) {
      yTop = Math.min(yTop, d.y);
      yBot = Math.max(yBot, d.y);
    }
  }
  if (!Number.isFinite(yTop)) [yTop, yBot] = [0, HEADER];
  const snap = (v, up) => (up ? Math.ceil(v / STEP) : Math.floor(v / STEP)) * STEP;
  const pinY = (id, port, out) => {
    const n = byId.get(id);
    return n.y + pinOffset(n, port, out);
  };
  // A die's parameters (the strip) and its band under the strip.
  const params = die?.params ?? null;
  const pEdges = die?.edges ?? [];
  const connected = Boolean(params && params.outs.length >= CONNECTOR_MIN);
  const bandNets = params ? [...new Set(pEdges.map((e) => `${PARAMS}\n${e.from.port}`))] : [];
  const feedbackCount = edges.filter((e, i) => back.has(i)).length;
  const side = (w) => (params ? 'below' : (w.ya + w.yb) / 2 < (yTop + yBot) / 2 ? 'above' : 'below');
  const sides = { above: 0, below: 0 };
  // The die's top and bottom, its frame's pins on its edges (as near the pin each feeds first as order and room allow).
  let top = null;
  let bottom = null;
  const inputs = byId.get(INPUTS);
  const outputs = byId.get(OUTPUTS);
  if (die) {
    for (const e of edges) {
      if (back.has(edges.indexOf(e))) {
        const ya = pinY(e.from.node, e.from.port, true);
        const yb = pinY(e.to.node, e.to.port, false);
        sides[side({ ya, yb })] += 1;
      }
    }
    top = params ? snap(yTop - PARAM_GAP / 2 - (bandNets.length + 1) * TRACK - (connected ? combDepth(params.outs.length) : 0), false) : snap(yTop - DIE_MARGIN - sides.above * TRACK - (sides.above ? GAP_Y : 0), false);
    bottom = snap(yBot + DIE_MARGIN + sides.below * TRACK + (sides.below ? GAP_Y : 0), true);
    const spread = (want, a, b) => settle(want, a, b, (b - a) / (2 * (want.length + 1)));
    if (inputs) {
      const want = inputs.outs.map((p, i) => {
        const sinks = edges.filter((e) => e.from.node === INPUTS && e.from.port === p.name).map((e) => ({ l: layer.get(e.to.node) ?? 0, y: pinY(e.to.node, e.to.port, false) }));
        sinks.sort((a, b) => a.l - b.l || a.y - b.y);
        return { p, i, y: sinks.length ? sinks[0].y : inputs.y + pinOffset(inputs, p.name, true) };
      });
      // In the interface's order (the package's pins keep it), each as near the height it wants as that allows.
      want.sort((a, b) => a.i - b.i);
      const ys = spread(want.map((w) => w.y), top, bottom);
      inputs.pinAt = new Map(want.map((w, k) => [`out\n${w.p.name}`, { dx: 0, dy: ys[k] - top, side: 'right' }]));
      Object.assign(inputs, { y: top, h: bottom - top, w: 0 });
    }
    if (outputs) {
      const want = outputs.ins.map((p, i) => {
        const from = edges.find((e) => e.to.node === OUTPUTS && e.to.port === p.name);
        return { p, i, y: from ? pinY(from.from.node, from.from.port, true) : outputs.y + pinOffset(outputs, p.name, false) };
      });
      // In the interface's order (the package's pins keep it), each as near the height it wants as that allows.
      want.sort((a, b) => a.i - b.i);
      const ys = spread(want.map((w) => w.y), top, bottom);
      outputs.pinAt = new Map(want.map((w, k) => [`in\n${w.p.name}`, { dx: 0, dy: ys[k] - top, side: 'left' }]));
      Object.assign(outputs, { y: top, h: bottom - top, w: 0 });
    }
  }
  // The plan, in the columns' terms.
  const moved = new Set();
  const colOf = (id) => {
    const n = byId.get(id);
    if (!n || n.pinned || moved.has(id)) return null;
    return layer.get(id) ?? null;
  };
  const spans = Array.from({ length: count }, () => []);
  for (const n of nodes) if (real(n) && !n.pinned && layer.has(n.id)) spans[layer.get(n.id)].push({ y0: n.y, y1: n.y + n.h });
  const planWires = edges.map((e, i) => ({ id: i, net: `${e.from.node}\n${e.from.port}`, from: e.from.node, to: e.to.node, into: `${e.to.node}\n${e.to.port}`, ya: pinY(e.from.node, e.from.port, true), yb: pinY(e.to.node, e.to.port, false), feedback: back.has(i), chain: lay.chains.get(i) ?? [] }));
  // Parameters: straight down into a chip at the top of its column, else from a gap kept above it (its pins right to left, top down).
  const topOf = new Map();
  for (const row of lay.rows) {
    const first = row.map((id) => byId.get(id)).find((n) => real(n) && !n.pinned);
    if (first) topOf.set(first.id, true);
  }
  const pinDx = (n, port) => {
    const at = n.pinAt?.get(`in\n${port}`);
    if (at) return at.dx;
    return n.topOrder?.has(port) ? TOP_PAD + n.topOrder.get(port) * TOP_PITCH : 0;
  };
  const stripMid = (() => {
    const xs = pEdges.map((e) => byId.get(e.to.node)).filter(Boolean).map((n) => n.x + n.w / 2);
    return xs.length ? xs.reduce((s, x) => s + x, 0) / xs.length : 0;
  })();
  const chX = (ch) => (lay.columns[Math.max(0, Math.min(count - 1, ch))]?.x ?? 0) + x0 + (lay.columns[Math.max(0, Math.min(count - 1, ch))]?.w ?? 0);
  const planParams = pEdges.map((e, k) => {
    const n = byId.get(e.to.node);
    const isTop = Boolean(n?.topOrder?.has(e.to.port));
    return {
      id: edges.length + k,
      net: `${PARAMS}\n${e.from.port}`,
      to: e.to.node,
      top: isTop && Boolean(topOf.get(e.to.node)),
      side: isTop ? 'top' : 'left',
      chipY: n?.y ?? 0,
      pinDx: n ? pinDx(n, e.to.port) : 0,
      yIn: n && !isTop ? pinY(e.to.node, e.to.port, false) : 0,
      fromLeft: (ch) => stripMid < chX(ch),
    };
  });
  const plan = planChannels({ count, colOf, spans, wires: planWires, params: params ? planParams.filter((p) => n0(p)) : [], side, yMin: params ? yTop : -Infinity });
  function n0(p) {
    return byId.has(p.to) && byId.get(p.to).kind === 'instance';
  }
  // The columns' x: each as wide as its widest box, each channel as its tracks need; a die's right edge on the grid.
  // A die's frame columns are zero wide: the channel beside one only as wide as its tracks need (its margin, as before).
  const frameSide = (ch) => Boolean(die) && ((ch === 0 && layer.get(INPUTS) === 0) || (ch === count - 2 && layer.get(OUTPUTS) === count - 1));
  const widthOf = (ch) => {
    const n = plan.channels.get(ch)?.n ?? 0;
    return frameSide(ch) ? Math.max(DIE_MARGIN, 2 * STUB + (n + 1) * TRACK) : channelWidth(n, ch < 0 || ch >= count - 1);
  };
  const columns = [];
  let x = x0 + widthOf(-1);
  for (let c = 0; c < count; c++) {
    let w = 0;
    for (const id of lay.rows[c]) w = Math.max(w, byId.get(id)?.w ?? 0);
    columns.push({ x, w });
    if (c + 1 < count) x += w + widthOf(c);
  }
  if (die && outputs && count > 1 && layer.get(OUTPUTS) === count - 1) {
    const extra = snap(columns[count - 1].x, true) - columns[count - 1].x;
    columns[count - 1].x += extra;
  }
  const widths = new Map([...plan.channels.keys()].map((ch) => [ch, ch >= 0 && ch < count - 1 ? columns[ch + 1].x - columns[ch].x - columns[ch].w : widthOf(ch)]));
  for (const node of nodes) {
    if (node.pinned || !layer.has(node.id)) continue;
    node.x = columns[layer.get(node.id)].x;
  }
  // A chip that, at its final x, would cover a stored chip or a control: down its column, else to the nearest free spot.
  pushDown();
  if (fixed.length) {
    const placed = [...fixed];
    for (const row of lay.rows) {
      for (const id of row) {
        const node = byId.get(id);
        if (!node || node.pinned || !real(node)) continue;
        if (placed.some((o) => near(node, o, CLEARANCE - 1))) {
          const at = placeNear(node, node, placed);
          if (at) {
            node.x = at.x;
            node.y = at.y;
            moved.add(node.id);
          }
        }
        placed.push(rectOf(node));
      }
    }
  }
  for (const node of nodes) {
    node.ins = node.ins.map((p) => ({ ...p, ...anchor(node, p.name, false) }));
    node.outs = node.outs.map((p) => ({ ...p, ...anchor(node, p.name, true) }));
  }
  const bottomLine = levelBottom(nodes);
  // The die's rectangle and its strip.
  let rect = null;
  if (die) {
    const left = inputs ? columns[0].x : snap(columns[0].x - widthOf(-1) - DIE_MARGIN, false);
    const right = outputs && layer.get(OUTPUTS) === count - 1 ? columns[count - 1].x : snap(columns[count - 1].x + columns[count - 1].w + widthOf(count - 1) + DIE_MARGIN, true);
    rect = { x: left, y: top, w: right - left, h: bottom - top };
    if (inputs) {
      inputs.x = left;
      inputs.outs = inputs.outs.map((p) => ({ ...p, ...anchor(inputs, p.name, true) }));
    }
    if (outputs) {
      outputs.x = right;
      outputs.ins = outputs.ins.map((p) => ({ ...p, ...anchor(outputs, p.name, false) }));
    }
    if (params) placeStrip({ params, pEdges, byId, rect, order: board.paramOrder ?? null, nodes });
  }
  const outerY = (o) => (o.side === 'above' ? yTop - GAP_Y / 2 - (o.track + 1) * TRACK : yBot + GAP_Y / 2 + (o.track + 1) * TRACK);
  const xOf = (v) => trackX(columns, v.ch, v.track, plan.channels.get(v.ch).n, widths.get(v.ch) ?? widthOf(v.ch));
  // The band's order (top down) against crossings among the parameters' runs.
  const bandAt = new Map();
  if (params) {
    const items = new Map();
    pEdges.forEach((e, k) => {
      const net = `${PARAMS}\n${e.from.port}`;
      const p = plan.plans.get(edges.length + k);
      const s = params.outs.find((q) => q.name === e.from.port);
      const b = anchor(byId.get(e.to.node), e.to.port, false);
      if (!items.has(net)) items.set(net, { net, xs: s.x, xe: [] });
      const v = p?.corners.find((c) => c.x?.v)?.x.v;
      items.get(net).xe.push(v ? xOf(v) : b.x);
    });
    const order = bandOrder([...items.values()]);
    const start = top + (connected ? combDepth(params.outs.length) : 0) + TRACK;
    order.forEach((net, k) => bandAt.set(net, start + k * LEG_LANE));
  }
  const planned = new Map();
  const ends = (e) => ({ a: e.from.node === PARAMS ? params.outs.find((p) => p.name === e.from.port) : anchor(byId.get(e.from.node), e.from.port, true), b: anchor(byId.get(e.to.node), e.to.port, false) });
  const touched = (e) => moved.has(e.from.node) || moved.has(e.to.node);
  [...edges, ...pEdges].forEach((e, i) => {
    const p = plan.plans.get(i);
    if (!p || touched(e)) return;
    const { a, b } = ends(e);
    planned.set(i, resolve(p.corners, { a, b, xOf, outerY, bandY: (net) => bandAt.get(net) }));
  });
  // Every wire: the planned route where it is clear, else the channel router's, else (a die) the maze's.
  let lane = 0;
  const asked = [...edges, ...pEdges].map((e, i) => {
    const { a, b } = ends(e);
    const feedback = back.has(i) && i < edges.length;
    if (feedback) lane += 1;
    const chain = lay.chains.get(i);
    const still = (id) => !moved.has(id) && !byId.get(id)?.pinned;
    const straight = i < edges.length && Boolean(chain?.length) && !feedback && still(e.from.node) && still(e.to.node);
    return {
      id: i,
      net: `${e.from.node}\n${e.from.port}`,
      from: e.from.node,
      to: e.to.node,
      a,
      b,
      feedback,
      under: feedback ? laneY(bottomLine, lane) : null,
      lane: feedback ? lane : 0,
      span: Math.abs((layer.get(e.to.node) ?? 0) - (layer.get(e.from.node) ?? 0)),
      planOnly: i >= edges.length,
      stations: straight ? chain.map((d) => ({ x0: columns[d.layer].x, x1: columns[d.layer].x + columns[d.layer].w, y: d.y })) : null,
      edge: e,
    };
  });
  const boxes = nodes.filter((n) => real(n)).map(({ id, x, y, w, h }) => ({ id, x, y, w, h }));
  boxes.push(...controlRects.map((r, k) => ({ id: `@plate:${k}`, ...r })));
  const nameOf = (w) => String(w.edge.written?.from ?? `${w.edge.from.node}.${w.edge.from.port}`).replace(/^\//, '');
  const area = rect ? { x0: rect.x, x1: rect.x + rect.w, y0: rect.y, y1: rect.y + rect.h } : null;
  const fallback = die
    ? (taken) => {
        const pins = nodes.flatMap((n) => [...n.ins.map((p) => ({ x: p.x, y: p.y, side: p.side ?? 'left' })), ...n.outs.map((p) => ({ x: p.x, y: p.y, side: p.side ?? 'right' }))]);
        if (params) pins.push(...params.outs.map((p) => ({ x: p.x, y: p.y, side: 'bottom' })));
        const maze = new Maze(boxes, asked.flatMap((w) => [w.a, w.b]), taken, area, pins);
        return {
          route: (w) => maze.route(w.a, w.b, w.net, { budget: DIE_STATES, from: w.a.side ?? 'right', into: w.b.side ?? 'left' }),
          take: (corners, net) => {
            const id = maze.netId(net);
            for (let k = 1; k < corners.length; k++) maze.takeSegment(corners[k - 1], corners[k], id);
          },
          maze,
        };
      }
    : null;
  let mazeOf = null;
  const { routes, labels } = routeWires(boxes, asked, {
    nameOf,
    fanout: false,
    planned,
    fallback: fallback
      ? (taken) => {
          mazeOf = fallback(taken);
          return mazeOf;
        }
      : null,
  });
  // What only the planner routes (a parameter into a top pin, a die's frame wire it found no way for): the maze, around everything drawn.
  const leftover = asked.filter((w, i) => routes[i]?.planOnly);
  if (leftover.length) {
    if (!mazeOf) {
      const taken = [];
      routes.forEach((r, i) => {
        if (r?.planOnly || r?.labelled) return;
        for (let k = 1; k < r.corners.length; k++) taken.push(Object.assign([r.corners[k - 1], r.corners[k]], { net: asked[i].net }));
      });
      mazeOf = fallback ? fallback(taken) : null;
    }
    const order = leftover.map((w) => ({ w, d: Math.abs(w.a.x - w.b.x) + Math.abs(w.a.y - w.b.y) })).sort((p, q) => p.d - q.d || p.w.id - q.w.id);
    for (const { w } of order) {
      const e = w.edge;
      const share = [...edges, ...pEdges].filter((o) => o.to.node === e.to.node && o.to.port === e.to.port).map((o) => `${o.from.node}\n${o.from.port}`);
      const bus = e.from.node === PARAMS && params?.connector ? 'bus:params' : null;
      const corners = mazeOf?.maze.route(w.a, w.b, w.net, { bus, from: w.a.side ?? 'right', into: w.b.side ?? 'left', share, budget: 2 * DIE_STATES }) ?? null;
      if (corners) {
        const clean = simplify(corners);
        mazeOf.take(clean, w.net);
        routes[w.id] = { corners: clean, labelled: false };
      } else routes[w.id] = { corners: [w.a, w.b], labelled: true, whole: zCorners(w.a, w.b) };
    }
  }
  const wires = asked.map((w, i) => {
    const wire = boardWire(i, w.edge, w, routes[i]);
    if (w.edge.from.node === PARAMS && params?.connector) wire.bus = 'bus:params';
    return wire;
  });
  if (params) nodes.push(params);
  const finished = finishBoard(nodes, wires, labels, bottomLine, board, lay.crossings, { obstacles: controlRects, area });
  if (rect) {
    finished.bounds = rect;
    finished.board.die = rect;
  }
  return finished;
}

/**
 * A die's parameters' strip on its top edge (ADR 0047 §8, phase 5): in the
 * package's order where the level around gives one, else over the pins they
 * set; four or more are one connector, packed CONNECTOR_PITCH apart over
 * the middle of what they set.
 */
function placeStrip({ params, pEdges, byId, rect, order, nodes }) {
  const { x: left, y: top } = rect;
  const right = rect.x + rect.w;
  let x0 = Infinity;
  for (const n of nodes) if (n.kind === 'instance') x0 = Math.min(x0, n.x);
  if (!Number.isFinite(x0)) x0 = left;
  const want = params.outs.map((p, i) => {
    const xs = pEdges.filter((e) => e.from.port === p.name).map((e) => anchor(byId.get(e.to.node), e.to.port, false).x);
    return { p, i, x: xs.length ? xs.reduce((a, b) => a + b, 0) / xs.length : x0, o: order?.get(p.name) };
  });
  want.sort((a, b) => (a.o !== undefined && b.o !== undefined ? a.o - b.o : 0) || (a.o === undefined) - (b.o === undefined) || a.x - b.x || a.i - b.i);
  let xs;
  if (want.length >= CONNECTOR_MIN) {
    const span = (want.length - 1) * CONNECTOR_PITCH;
    const mid = want.reduce((s, w) => s + w.x, 0) / want.length;
    const first = Math.round(Math.min(right - STEP - span, Math.max(left + STEP, mid - span / 2)) / STEP) * STEP;
    xs = want.map((_, i) => first + i * CONNECTOR_PITCH);
    params.connector = { x0: xs[0] - CONNECTOR_PAD, x1: xs.at(-1) + CONNECTOR_PAD, count: want.length };
  } else xs = settle(want.map((w) => w.x), left, right, (right - left) / (2 * (want.length + 1)));
  const at = new Map(want.map((w, i) => [w.p.name, xs[i]]));
  params.outs = params.outs.map((p) => ({ ...p, x: at.get(p.name), y: top, side: 'bottom' }));
  Object.assign(params, { x: left, y: top, w: right - left, h: 0, layer: null, pinned: false });
}
