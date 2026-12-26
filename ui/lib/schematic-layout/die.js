// A composite’s die: its frame, its package’s shape and the pins’ order.

import { portGroups } from '../schematic-groups.js';
import { PU, TRACK } from '../board-layout.js';
import { CHAR, HEADER, INPUTS, MIN_WIDTH, OUTPUTS, PAD, ROW, TOP_PAD, TOP_PITCH } from './sizes.js';
import { insideKey } from './graph.js';

/**
 * The area of package `node` its die is drawn in (ADR 0047 §8): its body
 * below its header, inside its edges. A slot's face is not drawn while its
 * die is (it lifts), so the die has the whole body.
 */
export function dieArea(node) {
  return { x: node.x + PAD, y: node.y + HEADER, w: Math.max(1, node.w - 2 * PAD), h: Math.max(1, node.h - HEADER - PAD) };
}

/**
 * The transform of die `die` (an inside's layout, `bounds` its rectangle)
 * into package `node`'s rectangle (ADR 0047 §8, the owner's verdict on
 * 9e81dc8: a microscope): uniform, the die filling it, centred. `{k, x, y}`,
 * die → the package's level.
 */
export function dieLink(node, die) {
  const R = die.bounds;
  const k = Math.min(node.w / Math.max(R.w, 1e-9), node.h / Math.max(R.h, 1e-9));
  return { k, x: node.x + (node.w - R.w * k) / 2 - R.x * k, y: node.y + (node.h - R.h * k) / 2 - R.y * k };
}

/**
 * A package's share of its plain box's area (ADR 0047 §7; the note "Layered placement and channel routing", 2026-10-31):
 * dies laid out by flow are flatter than before, so a package of its die's shape at its whole area grew wider than its
 * place in a row of chips under the plate (the drum voices under the RHYTHM COMPOSER's columns); at 0.8 they keep it.
 */
export const PACKAGE_AREA = 0.8;

/** A package's pins keep at least this far apart (layout units; its die spreads them at least half an even share of an edge apart). */
export const PACKAGE_PITCH = 8;

/**
 * Package `node` given its die's shape (ADR 0047 §7, the owner's verdict on
 * 9e81dc8): the aspect of its die (`die.bounds`), about the area it had
 * (more when its pins or title need it: PACKAGE_PITCH between pins, its
 * title's width), its width in whole plate units and its height the width
 * over that aspect, rounded; and its pins where its die's interface pins
 * fall when the die is scaled into it (`dieLink`): inputs on its left edge,
 * outputs on its right, parameters on its top (`pinAt`, `topOrder`), one
 * geometry. A slot with a face keeps its size. Deterministic.
 */
export function shapePackage(node, die) {
  node.die = true;
  if (node.face || !(die?.bounds?.w > 0) || !(die?.bounds?.h > 0)) return node;
  const a = die.bounds.w / die.bounds.h;
  const frame = (id) => die.nodes.find((n) => n.id === id);
  const lefts = (frame(INPUTS)?.outs ?? []).filter((p) => node.ins.some((q) => q.name === p.name));
  const tops = (frame(PARAMS)?.outs ?? []).filter((p) => node.ins.some((q) => q.name === p.name));
  const rights = (frame(OUTPUTS)?.ins ?? []).filter((p) => node.outs.some((q) => q.name === p.name));
  const area = node.w * node.h * PACKAGE_AREA;
  let w = Math.sqrt(area * a);
  let h = w / a;
  const title = CHAR * Math.max(node.name.length, (node.subtitle ?? node.module).length) + 2 * PAD;
  const wMin = Math.max(MIN_WIDTH, title, PACKAGE_PITCH * 2 * (tops.length + 1));
  const hMin = Math.max(HEADER + PAD, PACKAGE_PITCH * 2 * (Math.max(lefts.length, rights.length) + 1));
  const grow = Math.max(1, wMin / w, hMin / h);
  w = Math.ceil((w * grow) / PU) * PU;
  h = Math.max(PU, Math.round(w / a));
  node.w = w;
  node.h = h;
  const t = dieLink({ x: 0, y: 0, w, h }, die);
  // On eighths of a unit: a connector's pins (ADR 0047 phase 5) lie closer than a unit on a small package.
  const map = (p) => ({ x: Math.round((p.x * t.k + t.x) * 8) / 8, y: Math.round((p.y * t.k + t.y) * 8) / 8 });
  const at = new Map();
  for (const p of lefts) at.set(`in
${p.name}`, { dx: 0, dy: map(p).y });
  for (const p of rights) at.set(`out
${p.name}`, { dx: w, dy: map(p).y });
  for (const p of tops) at.set(`in
${p.name}`, { dx: map(p).x, dy: 0, side: 'top' });
  node.pinAt = at;
  // Its die's connector (ADR 0047 phase 5): the same pin group on the package's top edge, labelled with its count.
  const strip = frame(PARAMS);
  if (strip?.connector) {
    const xs = tops.map((p) => map(p).x);
    node.connector = { dx0: Math.min(...xs) - 3, dx1: Math.max(...xs) + 3, count: tops.length, label: `params ×${tops.length}` };
  }
  const top = [...tops].sort((p, q) => p.x - q.x).map((p) => p.name);
  if (top.length) node.topOrder = new Map(top.map((name, i) => [name, i]));
  return node;
}

/** A die's parameters this many or more are one connector (ADR 0047 phase 5), their pins this far apart (die units), its outline this far past them. */
export const CONNECTOR_MIN = 4;

export const CONNECTOR_PITCH = 18;

export const CONNECTOR_PAD = 12;

/** A die's parameters' strip (ADR 0047 §8): the node on its top edge. */
export const PARAMS = '@params';

/** A die's edges lie this far (layout units) outside what it holds, where no interface pin sets them. */
export const DIE_MARGIN = 32;

/**
 * A die's parameters run in a band under its strip, LEG_LANE apart (the
 * Deck's Control band's pitch, ui/lib/plane-control.js `LANE`): one
 * bundle, not a field of tracks (the owner, 2026-11-02). Horizontals of
 * different nets may lie TRACK / 2 apart (board-route.js `freeH`). The
 * die keeps its height (room for TRACK per net), so its package's shape,
 * and the level around it, do not change: the room left is under the band.
 */
export const LEG_LANE = TRACK / 2;

/** Between a die's parameters' strip and its highest chip: room for the drops, at least. */
export const PARAM_GAP = 48;

/**
 * A die's frame (ADR 0047 §8, the coordinator's design after 63bbc55):
 * its parameters' pins moved off `@inputs` onto a strip `@params` (not
 * laid out with the chips: placed on the top edge after them), the chips'
 * parameters they alone set put on the chips' top edges (`topOrder`, as
 * the plate's chips have), and `@inputs` and `@outputs` zero wide (their
 * pins on the die's left and right edges). `{params, edges}`: the strip
 * (or null) and the export edges from it, taken out of the layered layout.
 */
export function dieFrame(level, nodes, byId, edges) {
  const names = new Set((level.parameters ?? []).map((p) => p.name));
  const inputs = byId.get(INPUTS);
  for (const id of [INPUTS, OUTPUTS]) {
    const n = byId.get(id);
    if (n) Object.assign(n, { w: 0, edge: true });
  }
  if (!inputs || !names.size) return { params: null, edges: [] };
  const pins = inputs.outs.filter((p) => names.has(p.name));
  if (!pins.length) return { params: null, edges: [] };
  inputs.outs = inputs.outs.filter((p) => !names.has(p.name));
  const params = { id: PARAMS, name: 'parameters', module: '', kind: 'input', composite: false, ins: [], outs: pins.map((p) => ({ ...p, side: 'bottom' })), w: 0, h: 0, edge: true };
  byId.set(PARAMS, params);
  const taken = edges.filter((e) => e.from.node === INPUTS && names.has(e.from.port));
  for (const e of taken) e.from = { node: PARAMS, port: e.from.port };
  // An input frame left with no pin is not drawn.
  if (!inputs.outs.length) {
    nodes.splice(nodes.indexOf(inputs), 1);
    byId.delete(INPUTS);
  }
  // Each chip's parameters the strip alone sets: on its top edge, in the strip's order.
  const order = new Map(pins.map((p, i) => [p.name, i]));
  const driven = new Set(edges.filter((e) => !taken.includes(e)).map((e) => `${e.to.node}\n${e.to.port}`));
  const tops = new Map();
  for (const e of taken) {
    const node = byId.get(e.to.node);
    if (!node || node.kind !== 'instance' || node.face || driven.has(`${e.to.node}\n${e.to.port}`)) continue;
    if (!tops.has(node)) tops.set(node, new Map());
    const own = tops.get(node);
    own.set(e.to.port, Math.min(own.get(e.to.port) ?? Infinity, order.get(e.from.port)));
  }
  for (const [node, own] of tops) {
    const keyed = [...own].sort((a, b) => a[1] - b[1] || node.ins.findIndex((p) => p.name === a[0]) - node.ins.findIndex((p) => p.name === b[0]));
    node.topOrder = new Map(keyed.map(([name], i) => [name, i]));
    const side = node.ins.filter((p) => !node.topOrder.has(p.name));
    const longest = (list) => Math.max(0, ...list.map((p) => p.name.length));
    node.w = Math.max(node.w, Math.ceil(CHAR * (longest(side) + longest(node.outs)) + 4 * PAD), 2 * TOP_PAD + (keyed.length - 1) * TOP_PITCH);
    node.h = HEADER + ROW * Math.max(1, side.length, node.outs.length) + PAD;
  }
  return { params, edges: taken };
}

/** Values near `want` (in its order), kept in order at least `gap` apart and within (`lo`, `hi`): pushed right, then back left from `hi`; whole units. */
export function settle(want, lo, hi, gap) {
  const n = want.length;
  const out = [];
  for (let i = 0; i < n; i++) out.push(Math.max(want[i], lo + gap * (i + 1), i ? out[i - 1] + gap : -Infinity));
  for (let i = n - 1; i >= 0; i--) out[i] = Math.min(out[i], hi - gap * (n - i), i + 1 < n ? out[i + 1] - gap : Infinity);
  return out.map((v) => Math.round(v));
}

/** How far out a stored position counts: beyond it the wires' grid would take more memory than a page has. */
const STORED_FAR = 50_000;

/** A node's stored position (`ui/schematic.toml`), or null (none, or no place on a drawing: the chip is laid out). */
export function storedAt(node, positions) {
  const stored = node.kind === 'instance' ? positions?.[node.name] : undefined;
  return stored && Math.abs(stored.x) <= STORED_FAR && Math.abs(stored.y) <= STORED_FAR ? stored : null;
}

/** A pin's row on its side of `node` as a fraction in [0, 1): what crossing minimisation orders by. */
export function pinFraction(node, name, out) {
  const at = node.pinAt?.get(`${out ? 'out' : 'in'}\n${name}`);
  if (at) return Math.min(0.999, Math.max(0, at.dy / Math.max(1, node.h)));
  const list = out ? node.outs : node.ins;
  const i = Math.max(0, list.findIndex((p) => p.name === name));
  return (i + 0.5) / Math.max(1, list.length);
}

export const rectOf = (n) => ({ x: n.x, y: n.y, w: n.w, h: n.h });

/** Between the plate and the board's first column: at least this, and room for the legs' tracks. */
export const PLATE_GAP = 64;

/** A source chip feeding this many chips or more is a global net's (the transport's clock): its nets are labels. */
export const GLOBAL_FANOUT = 3;

/** The maze's margin around everything drawn. */
export const MAZE_MARGIN = 64;

/** A die's maze searches this many states for a wire the channels found no way for (ADR 0047 phase 3: every inner net drawn). */
export const DIE_STATES = 12000;

/**
 * The legs of the plate's vias (`panel`, placed): `[{id, control, pin,
 * from, to, a, b, chip, writes}]`. A writer's leg runs from its pad's
 * output to the parameter or input it binds; a reader's from the output it
 * reads to its pad's input. A nested address, or a reader of an input,
 * has none.
 */
export function legsOf(panel, byId) {
  const legs = [];
  for (const c of panel) {
    for (const pin of c.binds) {
      if (!pin.role) continue;
      const chip = byId.get(pin.instance);
      if (!chip) continue;
      if (pin.writes) legs.push({ control: c, pin, chip: chip.id, from: { node: c.id, port: pin.name }, to: { node: chip.id, port: pin.port }, writes: true });
      else if (pin.role === 'out') legs.push({ control: c, pin, chip: chip.id, from: { node: chip.id, port: pin.port }, to: { node: c.id, port: pin.name }, writes: false });
    }
  }
  return legs;
}

/**
 * The pins of each chip ordered as its neighbours lie (ADR 0047 §6, the
 * owner's verdict: fewer crossings): a side's ports by the mean height of
 * what they connect to, its parameters likewise (a via's leg counts), the
 * unconnected after them in their order. Not a chip with port groups, a
 * slot or a face (their order is their interface's).
 */
export function orderPins(nodes, byId, edges, legs, factsOf = null) {
  const ys = new Map();
  const add = (node, side, port, y) => {
    const key = `${node}\n${side}\n${port}`;
    if (!ys.has(key)) ys.set(key, []);
    ys.get(key).push(y);
  };
  const centre = (n) => n.y + n.h / 2;
  for (const e of edges) {
    const a = byId.get(e.from.node);
    const b = byId.get(e.to.node);
    if (!a || !b) continue;
    add(e.from.node, 'outs', e.from.port, centre(b));
    add(e.to.node, 'ins', e.to.port, centre(a));
  }
  for (const l of legs) {
    const r = l.control.control.rect;
    add(l.chip, l.writes ? 'ins' : 'outs', l.pin.port, r.y + r.h / 2);
  }
  for (const node of nodes) {
    if (node.kind !== 'instance' || node.slot || node.face) continue;
    // A chip with port groups keeps its order within each kind (its interface's): only the two kinds may swap.
    const grouped = Boolean(node.groups);
    for (const side of ['ins', 'outs']) {
      const keyed = node[side].map((p, i) => {
        const list = ys.get(`${node.id}\n${side}\n${p.name}`);
        return { p, i, key: list ? list.reduce((s, v) => s + v, 0) / list.length : Infinity, kind: p.parameter ? 1 : 0 };
      });
      // Ports and parameters stay two groups; the group whose wires come from higher up is on top.
      const mean = (k) => {
        const v = keyed.filter((x) => x.kind === k && Number.isFinite(x.key)).map((x) => x.key);
        return v.length ? v.reduce((s, x) => s + x, 0) / v.length : Infinity;
      };
      const first = mean(1) < mean(0) ? 1 : 0;
      keyed.sort((u, v) => (u.kind === first ? 0 : 1) - (v.kind === first ? 0 : 1) || (grouped ? 0 : u.key - v.key) || u.i - v.i);
      node[side] = keyed.map((k) => k.p);
    }
    if (grouped && factsOf) {
      const facts = factsOf(insideKey(node));
      if (facts) node.groups = { ins: portGroups(node.ins, facts), outs: portGroups(node.outs, facts) };
    }
  }
}
