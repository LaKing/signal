// ADR 0047 phase 2 (tests 5–7, 9; the owner's verdict of 2026-10-30): the
// board as `layout` gives it for the example projects' top levels
// (ui/lib/schematic-layout.js `board`): one arrangement, deterministic, its
// snapshots, every connection drawn, nothing over a control, its measures
// under thresholds, and the budgets (layout under 50 ms, at most 5 000
// drawn elements). The structures are `graph`'s (ui/lib/fixtures/board/
// *.json, checked against the projects by
// crates/signal-project/tests/structure.rs; the studio's, board/studio.json,
// is its M2.11 structure, frozen with its panel when ADR 0051 §13 gave it a
// mixer). The plate is the projects'
// panels laid out as the page lays them at 1280 px, approximated by their
// structure (ui/lib/fixtures/board/plate-approx.js: the real cards, rows,
// the piano roll and the step grid; no browser here). Snapshots are
// written again with SIGNAL_WRITE_BOARD_SNAPSHOTS=1, only with a recorded
// reason.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync, existsSync } from 'node:fs';
import { layout } from './schematic-layout.js';
import { exportFacts } from './schematic-groups.js';
import { polylineMetrics } from './board-route.js';
import { shownWires } from './board-view.js';
import { bundleWires } from './schematic-bundle.js';
import { scene } from './schematic-scene.js';
import { fit, toScreen } from './schematic-view.js';
import { approximatePlate } from './fixtures/board/plate-approx.js';

const root = new URL('../../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');
const PROJECTS = {
  kick: 'ui/lib/fixtures/board/kick.json',
  studio: 'ui/lib/fixtures/board/studio.json',
  'studio-transport': 'ui/lib/fixtures/board/studio-transport.json',
  'physical-av': 'ui/lib/fixtures/board/physical-av.json',
  'library-demo': 'ui/lib/fixtures/board/library-demo.json',
};
const SNAPSHOTS = new URL('ui/lib/fixtures/board/snapshots.json', root);

/**
 * The thresholds of the measures (rule 6: they fail a regression, they
 * choose nothing). Measured on 2026-10-30, about 10 % headroom. The studio
 * on its measured plate: 64 crossings, length 49 292, 1 labelled net (the
 * synth's output across the plate into the echo, which finds no way within
 * the router's budget). About 30 of the crossings are the drum machine's
 * two ordered buses meeting: the sequencer's triggers under the voice row
 * and each voice's output dropping to the mixers' bus below them; on that
 * row no layout with the inputs left and the outputs right avoids them. The
 * coordinator's targets for the studio (under 25 crossings, a length under
 * 25 000) are NOT met (ADR 0047's notes). Kick at most 2 crossings, as
 * before the plate design. The others on approximated plates.
 */
const LIMITS = {
  // ADR 0047 phase 5 (the owner, 2026-10-30: "wires on every level, no labelled invisible nets"): no label anywhere; the nets
  // that were labels are wires now, so the boards with labels before cross and run more (measured, then about 10 % headroom):
  // kick 5 → 6 crossings, length 3 372 → 4 157 (its drums' clock); studio 57 → 61, 51 689 → 53 403 (its synth's connector and
  // the room for its ribbon); studio-transport 64 → 163, 59 230 → 93 424 (its ten labelled nets, the transport's clock among
  // them, across its approximated plate); physical-av 29 → 41, 11 573 → 13 247; library-demo as it was.
  // 2026-11-05: the kick's beats and ghost notes meet in a std.merge (ADR 0054 phase 2), a card more: 6 → 10 crossings.
  kick: { crossings: 12, length: 4600, labels: 0 },
  studio: { crossings: 68, length: 58700, labels: 0 },
  'studio-transport': { crossings: 180, length: 103000, labels: 0 },
  'physical-av': { crossings: 46, length: 14600, labels: 0 },
  'library-demo': { crossings: 10, length: 18600, labels: 0 },
};

/**
 * The studio's panel as its plate was measured (ui/lib/fixtures/board/studio-plate.json, 2026-10-30): frozen
 * when ADR 0051 phase 1 moved the tempo knob to a TRANSPORT card, so the board's measured vias keep their controls.
 */
const STUDIO_PANEL = 'ui/lib/fixtures/board/studio-main.txt';

function project(name) {
  const graph = JSON.parse(read(PROJECTS[name]));
  const panel = new URL(name === 'studio' ? STUDIO_PANEL : `projects/${name}/ui/main.html`, root);
  let plate = existsSync(panel) ? approximatePlate(readFileSync(panel, 'utf8')) : { vias: new Map(), obstacles: [], cards: [], plate: null, controls: [] };
  // The studio's plate as the page measured it (2026-10-30, ui/lib/fixtures/board/studio-plate.json).
  if (name === 'studio') {
    const fx = JSON.parse(read('ui/lib/fixtures/board/studio-plate.json'));
    plate = { controls: plate.controls, vias: new Map(fx.vias), obstacles: fx.obstacles, cards: fx.cards, plate: fx.size };
  }
  return { graph, plate, factsOf: (m) => exportFacts(graph.composites?.[m] ?? null) };
}

const dies = new WeakMap();

/** A composite's die (ADR 0047 phase 3): its inside laid out as a board of its own, once per graph, as the page lays it (`dieOf`). */
function dieOf(g) {
  if (dies.has(g)) return dies.get(g);
  const factsOf = (m) => exportFacts(g.composites?.[m] ?? null);
  const cache = new Map();
  // Its parameters in the order of its package's top pins (the vias'), as the page's `dieFor`.
  const of = (node) => {
    if (!cache.has(node.module)) cache.set(node.module, g.composites?.[node.module] ? layout(g.composites[node.module], {}, { factsOf, board: { die: true, dieOf: of, paramOrder: node.topOrder ?? null } }) : null);
    return cache.get(node.module);
  };
  dies.set(g, of);
  return of;
}

function boardOf(name, positions = {}, graphOf = (g) => g) {
  return boardLayout(name, positions, graphOf)();
}

/** `boardOf`'s layout as a function, its project read and parsed once (the budget times the layout alone). */
function boardLayout(name, positions = {}, graphOf = (g) => g) {
  const { graph, plate } = project(name);
  const g = graphOf(graph);
  return () => layout(g.top, positions, { factsOf: (m) => exportFacts(g.composites?.[m] ?? null), controls: plate.controls, board: { vias: plate.vias, obstacles: plate.obstacles, plate: plate.plate, cards: plate.cards, dieOf: dieOf(g) } });
}

/** What a snapshot keeps of a board: boxes, routes' corners, labels. */
function snapshot(b) {
  return {
    nodes: b.nodes.map((n) => [n.id, n.x, n.y, n.w, n.h]),
    wires: b.wires.map((w) => [w.id, w.labelled ? 'L' : '', ...w.corners.flatMap((p) => [p.x, p.y])]),
    labels: b.board.labels.map((l) => [l.side, l.text, l.at.x, l.at.y]),
    metrics: b.board.metrics,
  };
}

/** `value` with every object's keys in reverse order (arrays as they are). */
function reversedKeys(value) {
  if (Array.isArray(value)) return value.map(reversedKeys);
  if (value && typeof value === 'object') return Object.fromEntries(Object.keys(value).reverse().map((k) => [k, reversedKeys(value[k])]));
  return value;
}

const intersects = (a, b) => a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;

test('determinism (test 5): the same level twice, and with every object’s keys in another order, gives the same board', () => {
  for (const name of Object.keys(PROJECTS)) {
    const a = snapshot(boardOf(name));
    assert.deepEqual(snapshot(boardOf(name)), a, name);
    assert.deepEqual(snapshot(boardOf(name, {}, reversedKeys)), a, `${name}, keys reversed`);
  }
});

test('snapshots (test 5): the example projects’ boards are as recorded', () => {
  const now = {};
  for (const name of Object.keys(PROJECTS)) now[name] = snapshot(boardOf(name));
  if (process.env.SIGNAL_WRITE_BOARD_SNAPSHOTS) writeFileSync(SNAPSHOTS, `${JSON.stringify(now)}\n`);
  const recorded = JSON.parse(readFileSync(SNAPSHOTS, 'utf8'));
  for (const name of Object.keys(PROJECTS)) assert.deepEqual(now[name], recorded[name], `${name}: changed; write again with SIGNAL_WRITE_BOARD_SNAPSHOTS=1 and record why`);
});

test('no chip and no wire over a control of the plate; no wire under a chip but its own ends (test 6)', () => {
  for (const name of Object.keys(PROJECTS)) {
    const { plate } = project(name);
    const b = boardOf(name);
    const chips = b.nodes.filter((n) => n.kind !== 'control');
    for (const chip of chips) {
      for (const o of plate.obstacles) assert.ok(!intersects(chip, o), `${name}: ${chip.id} over a control`);
      for (const other of chips) assert.ok(other === chip || !intersects(chip, other), `${name}: ${chip.id} over ${other.id}`);
    }
    for (const w of b.wires) {
      if (w.labelled) continue;
      // A leg leaves its own control and pad; every other segment keeps clear of every control.
      const via = b.nodes.find((n) => n.kind === 'control' && (n.id === w.from.node || n.id === w.to.node));
      for (let k = 1; k < w.corners.length; k++) {
        const [p, q] = [w.corners[k - 1], w.corners[k]];
        assert.ok(p.x === q.x || p.y === q.y, 'orthogonal');
        const seg = { x: Math.min(p.x, q.x), y: Math.min(p.y, q.y), w: Math.abs(q.x - p.x) || 0.001, h: Math.abs(q.y - p.y) || 0.001 };
        for (const o of plate.obstacles) {
          if (via && o.x === via.control.rect.x && o.y === via.control.rect.y && o.w === via.control.rect.w && o.h === via.control.rect.h) continue;
          assert.ok(!intersects(seg, o), `${name}: ${w.label} over a control at ${o.x},${o.y}`);
        }
        for (const n of chips) {
          if ((k === 1 && n.id === w.from.node) || (k === w.corners.length - 1 && n.id === w.to.node)) continue;
          assert.ok(!intersects(seg, n), `${name}: ${w.label} under ${n.id}`);
        }
      }
    }
  }
});

test('every connection and every leg is drawn, at every zoom: none vanishes, the labels never change (the owner’s verdict)', () => {
  for (const name of Object.keys(PROJECTS)) {
    const { graph } = project(name);
    const b = boardOf(name);
    // Every connection of the level has its wire, routed or labelled at both ends.
    const connections = b.wires.filter((w) => w.kind !== 'binding');
    assert.equal(connections.length, (graph.top.connections ?? []).length, `${name}: a wire per connection`);
    for (const w of b.wires) {
      assert.ok(w.corners.length >= 2, `${name}: ${w.label} drawn`);
      if (w.labelled) assert.ok(b.board.labels.some((l) => l.wire === w.id), `${name}: ${w.label} labelled`);
    }
    // At any scale the scene keeps every wire of the board that crosses the view (review 2026-10-31: only the view culls,
    // never the zoom), and the drawing bundles none away. A wire is checked here by points sampled along it.
    const viewport = { w: 1600, h: 1000 };
    const crosses = (w, view) =>
      w.points.some((p, i) => {
        const q = w.points[i + 1] ?? p;
        for (let t = 0; t <= 1; t += 1 / 64) {
          const s = toScreen(view, { x: p.x + (q.x - p.x) * t, y: p.y + (q.y - p.y) * t });
          if (s.x >= 0 && s.x <= viewport.w && s.y >= 0 && s.y <= viewport.h) return true;
        }
        return false;
      });
    for (const k of [0.01, 0.05, 0.2, 1, 4, 40]) {
      const view = { x: -b.bounds.x * k, y: -b.bounds.y * k, k };
      const drawn = scene({ layoutOf: (level) => (level === '' ? b : null), view, viewport, pinned: new Set() });
      const top = drawn.levels.find((l) => l.path === '');
      const kept = new Set(top.wires);
      for (const w of b.wires) if (crosses(w, view)) assert.ok(kept.has(w), `${name} at ${k}: ${w.label} crosses the view, drawn`);
      const items = bundleWires(top.wires, k, { fanned: true });
      assert.equal(items.length, top.wires.length, `${name} at ${k}: none folded`);
    }
    // The whole board in view: every wire.
    const whole = scene({ layoutOf: (level) => (level === '' ? b : null), view: fit(b.bounds, viewport), viewport, pinned: new Set() });
    assert.equal(whole.levels[0].wires.length, b.wires.length, `${name} fitted: every wire`);
  }
});

test('measures under their thresholds: crossings, length, and labels only for a fan-out, a global net or no way', () => {
  const report = [];
  for (const name of Object.keys(PROJECTS)) {
    const b = boardOf(name);
    const m = b.board.metrics;
    report.push([name, m, `${name}: ${m.crossings} crossings, ${m.bends} bends, length ${m.length}, ${m.labels} labelled nets, ${b.wires.filter((w) => w.kind === 'binding').length} legs`]);
  }
  console.log(report.map((r) => r[2]).join('\n'));
  for (const [name, m] of report) {
    assert.ok(m.crossings <= LIMITS[name].crossings, `${name}: ${m.crossings} crossings`);
    assert.ok(m.length <= LIMITS[name].length, `${name}: length ${m.length}`);
    assert.ok(m.labels <= LIMITS[name].labels, `${name}: ${m.labels} labelled nets`);
  }
});

test('each chip under its own controls (the coordinator’s design): the synth below MONO SYNTH’s knobs, each drum voice under its column; a stored position wins, moved off a control', () => {
  const b = boardOf('studio');
  const { plate } = project('studio');
  const chip = (id) => b.nodes.find((n) => n.id === id);
  const vias = (id) => b.wires.filter((w) => w.kind === 'binding' && w.to.node === id).map((w) => b.nodes.find((n) => n.id === w.from.node).control.rect);
  const synthKnobs = vias('synth');
  const synth = chip('synth');
  assert.ok(synth.y >= Math.max(...synthKnobs.map((r) => r.y + r.h)), 'below its knobs');
  assert.ok(synth.y < 1150, 'inside MONO SYNTH (the piano roll’s area is free: the pattern editors are no vias)');
  for (const voice of ['kick', 'snare', 'clap', 'hats', 'tom', 'rim', 'cymbal']) {
    const rects = vias(voice);
    const cx = rects.reduce((s, r) => s + r.x + r.w / 2, 0) / rects.length;
    const c = chip(voice);
    assert.ok(Math.abs(c.x + c.w / 2 - cx) <= 40, `${voice} under its column (${Math.round(c.x + c.w / 2)} against ${Math.round(cx)})`);
    assert.ok(c.y >= Math.max(...rects.map((r) => r.y + r.h)), `${voice} below its knobs`);
  }
  // Its parameters on its top edge, in its vias' x order: a comb that never crosses itself.
  const tops = synth.ins.filter((p) => p.side === 'top');
  assert.equal(tops.length, synth.ins.filter((p) => p.parameter).length);
  const viaX = (pin) => {
    const leg = b.wires.find((w) => w.kind === 'binding' && w.to.node === 'synth' && w.to.port === pin.name);
    return leg ? b.nodes.find((n) => n.id === leg.from.node).control.rect.x : Infinity;
  };
  tops.sort((p, q) => p.x - q.x);
  // ADR 0047 phase 5: in its ribbons' order (`legPlan`: per row west of the channel and east of it, each by its via's x, the lower
  // rows outside the upper), so the ribbon into its connector never crosses itself; without a plan, in its vias' x order.
  if (synth.legPlan) {
    const rank = new Map();
    synth.legPlan.order.forEach((l, i) => {
      if (!rank.has(l.pin.port)) rank.set(l.pin.port, i);
    });
    const ranked = tops.filter((p) => rank.has(p.name));
    for (let i = 1; i < ranked.length; i++) assert.ok(rank.get(ranked[i].name) > rank.get(ranked[i - 1].name), `${ranked[i].name} in its ribbons' order`);
  } else for (let i = 1; i < tops.length; i++) assert.ok(tops[i].y === synth.y && viaX(tops[i]) >= viaX(tops[i - 1]), `${tops[i].name} in its via's x order`);
  const pinned = boardOf('studio', { synth: { x: 4000, y: 40 } });
  assert.deepEqual(pinned.nodes.filter((n) => n.id === 'synth').map((n) => [n.x, n.y, n.pinned]), [[4000, 40, true]]);
  const over = plate.obstacles[0];
  const moved = boardOf('studio', { kick: { x: over.x, y: over.y } }).nodes.find((n) => n.id === 'kick');
  for (const o of plate.obstacles) assert.ok(!intersects(moved, o), 'moved off the controls');
  // The kind toggles move nothing (the layout never reads them).
  assert.ok(shownWires(b.wires, ['events'], new Set(), (w) => w.id).every((w) => w.shape !== 'events'));
});

/** About how many SVG elements a board draws (a model of the drawing: an estimate, not a count of a DOM). */
function elements(b) {
  let n = 0;
  for (const node of b.nodes) {
    const pins = node.ins.length + node.outs.length;
    if (node.kind === 'control') n += 2 + pins;
    else n += 1 + 1 + 1 + 2 + pins * 3;
  }
  return n + b.wires.length + b.board.labels.length * 2;
}

/**
 * The budget's clock (review 2026-10-31: the 50 ms budget failed on a
 * loaded machine at 60.3, 50.3 and 49.1 ms). A layout is timed alone (its
 * project read and parsed before), between two runs of `calibrate`, a fixed
 * workload of the same kind (objects, a Map, sorting, float maths) that
 * shares no code with the layout; each time is scaled by how fast the
 * machine ran that workload just then against CALIBRATE_MS, its time on the
 * owner's Mac (an M-series P-core, best of 200 under load: 10.1 ms). The
 * budget is thus in that machine's milliseconds, on any machine and under
 * any load. The best of at least 5 such times counts, up to 20 while it is
 * over the budget (a pause of the collector or a slow core lands in some
 * runs, not in all). A regression of the layout is not scaled away: the
 * calibration does not run its code. A machine that runs the calibration
 * more than 4 times slower than the reference is scaled by 4 only.
 */
const CALIBRATE_MS = 10;
function calibrate() {
  let seed = 12345;
  const random = () => (seed = (seed * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff;
  const items = [];
  for (let i = 0; i < 6000; i++) items.push({ id: i, x: random() * 1000, y: random() * 1000 });
  const grid = new Map();
  for (const it of items) {
    const key = `${Math.floor(it.x / 50)},${Math.floor(it.y / 50)}`;
    if (!grid.has(key)) grid.set(key, []);
    grid.get(key).push(it);
  }
  let sum = 0;
  for (const it of items) {
    const cx = Math.floor(it.x / 50);
    const cy = Math.floor(it.y / 50);
    for (let dx = -1; dx <= 1; dx++) for (let dy = -1; dy <= 1; dy++) for (const o of grid.get(`${cx + dx},${cy + dy}`) ?? []) sum += Math.hypot(o.x - it.x, o.y - it.y);
  }
  items.sort((a, b) => a.x * 3 + a.y - (b.x * 3 + b.y));
  return sum + items[0].id;
}

/** `run`'s time in the reference machine's milliseconds (above): `{best, raw, scale}` of the best run. */
function budgetTime(run, budget) {
  const time = (fn) => {
    const t = performance.now();
    fn();
    return performance.now() - t;
  };
  calibrate();
  let best = { best: Infinity, raw: Infinity, scale: 1 };
  for (let i = 0; i < 20 && (i < 5 || best.best >= budget); i++) {
    const before = time(calibrate);
    const raw = time(run);
    const after = time(calibrate);
    const scale = Math.max(1 / 4, CALIBRATE_MS / ((before + after) / 2));
    if (raw * scale < best.best) best = { best: raw * scale, raw, scale };
  }
  return best;
}

test('budgets (test 9): each board laid out in under 50 ms, at most 5 000 elements drawn', () => {
  const report = [];
  for (const name of Object.keys(PROJECTS)) {
    // The dies are laid out once per graph (as the page caches them), outside the top level's time.
    const run = boardLayout(name);
    run();
    const { best, raw, scale } = budgetTime(run, 50);
    const count = elements(run());
    report.push(`${name}: ${best.toFixed(1)} ms (measured ${raw.toFixed(1)} ms, the machine ×${(1 / scale).toFixed(2)} the reference), ~${count} elements`);
    assert.ok(best < 50, `${name}: ${best.toFixed(1)} ms (measured ${raw.toFixed(1)} ms ×${scale.toFixed(2)})`);
    assert.ok(count <= 5000, `${name}: ${count} elements`);
  }
  // Measured, never deciding (rule 6): the curved layout's crossings against the board's, without a plate.
  for (const name of ['studio', 'library-demo']) {
    const { graph, factsOf } = project(name);
    const old = layout(graph.top, {}, { factsOf });
    const was = polylineMetrics(old.wires.map((w) => ({ points: w.points, net: `${w.from.node}.${w.from.port}` })));
    const now = layout(graph.top, {}, { factsOf, board: {} }).board.metrics;
    report.push(`${name}: curves ${was.crossings} crossings; the board without a plate ${now.crossings}`);
  }
  console.log(report.join('\n'));
});

test('vias (§5): a small pad at its control’s middle, its legs real wires dropping from its bottom', () => {
  const b = boardOf('studio');
  const vias = b.nodes.filter((n) => n.kind === 'control');
  assert.ok(vias.length > 40);
  for (const v of vias) {
    const r = v.control.rect;
    assert.ok(v.w <= 24 && v.h < r.h, 'a pad, not the control');
    assert.ok(Math.abs(v.x + v.w / 2 - (r.x + r.w / 2)) <= 4 && Math.abs(v.y + v.h / 2 - (r.y + r.h / 2)) <= 1, 'at its middle');
  }
  const legs = b.wires.filter((w) => w.kind === 'binding');
  assert.ok(legs.length > 40 && legs.every((w) => !w.labelled), 'every leg a wire');
  for (const w of legs.filter((x) => x.from.node.startsWith('@control:'))) assert.ok(w.corners[1].x === w.corners[0].x && w.corners[1].y > w.corners[0].y, `${w.label}: drops`);
});

test('the drum row: its mixers below the row in its card, the triggers one ordered bus, the end of the flow in one row', () => {
  const b = boardOf('studio');
  const chip = (id) => b.nodes.find((n) => n.id === id);
  const voices = ['kick', 'snare', 'clap', 'hats', 'tom', 'rim', 'cymbal'].map(chip);
  const bottom = Math.max(...voices.map((v) => v.y + v.h));
  for (const id of ['drum_a', 'drum_b']) assert.ok(chip(id).y > bottom, `${id} below the row`);
  // The sequencer's wires into the row cross one another only where one voice takes two of its nets (hats' closed and open).
  const triggers = b.wires.filter((w) => w.from.node === 'drums' && voices.some((v) => v.id === w.to.node));
  let crossings = 0;
  for (const p of triggers) {
    for (const q of triggers) {
      if (p === q || p.from.port === q.from.port) continue;
      for (let i = 1; i < p.corners.length; i++) {
        for (let j = 1; j < q.corners.length; j++) {
          const [a, c] = [p.corners[i - 1], p.corners[i]];
          const [d, e] = [q.corners[j - 1], q.corners[j]];
          if (a.y === c.y && d.x === e.x && d.x > Math.min(a.x, c.x) && d.x < Math.max(a.x, c.x) && a.y > Math.min(d.y, e.y) && a.y < Math.max(d.y, e.y)) crossings++;
        }
      }
    }
  }
  assert.ok(crossings <= 2, `the triggers cross ${crossings} times`);
  // bus → dc → limiter → out: one row, left to right.
  const chain = ['bus', 'dc', 'limiter', 'out'].map(chip);
  for (let i = 1; i < chain.length; i++) assert.ok(chain[i].x > chain[i - 1].x + chain[i - 1].w, `${chain[i].id} right of ${chain[i - 1].id}`);
});

test('each card’s schematic stays in its card (the owner’s verdict on 7a62595): its chips in its rectangle, or beside the plate at its height when it has no room', () => {
  const b = boardOf('studio');
  const { plate } = project('studio');
  const cards = Object.fromEntries(plate.cards.map((c) => [c.title, c]));
  const inside = (n, c) => n.x >= c.x && n.y >= c.y && n.x + n.w <= c.x + c.w && n.y + n.h <= c.y + c.h;
  const chip = (id) => b.nodes.find((n) => n.id === id);
  // Bound to the card's controls, or fed and feeding mostly within it (the melody feeds the synth).
  for (const id of ['synth', 'melody']) assert.ok(inside(chip(id), cards['MONO SYNTH']), `${id} in MONO SYNTH`);
  for (const id of ['drums', 'transport', 'kick', 'snare', 'clap', 'hats', 'tom', 'rim', 'cymbal', 'drum_a', 'drum_b']) assert.ok(inside(chip(id), cards['RHYTHM COMPOSER']), `${id} in RHYTHM COMPOSER`);
  // The echo's package has its die's shape since ADR 0047 phase 3 (the owner's verdict on 9e81dc8): in its card when
  // it fits between the knobs, else in its card's margin beside the plate (left or right) at its card's height.
  const echo = chip('echo');
  const tape = cards['TAPE ECHO'];
  assert.ok(inside(echo, tape) || ((echo.x >= plate.plate.w || echo.x + echo.w <= 0) && echo.y >= tape.y && echo.y + echo.h <= tape.y + tape.h), 'echo in TAPE ECHO or beside it');
  // The master card has no room for a chip: its chain lies beside the plate, at its height.
  const master = cards.master;
  for (const id of ['bus', 'dc', 'limiter', 'out']) {
    const n = chip(id);
    assert.ok(n.x >= plate.plate.w && n.y >= master.y && n.y + n.h <= master.y + master.h, `${id} beside the plate at master's height`);
  }
  // The sections: each card's, holding its chips; drawn on the Board.
  assert.equal(b.board.sections.length, plate.cards.length);
  for (const s of b.board.sections) assert.ok(s.x <= s.card.x && s.y <= s.card.y && s.x + s.w >= s.card.x + s.card.w && s.y + s.h >= s.card.y + s.card.h);
  // A wire between two chips of one card stays in that card's section.
  const cardOfChip = new Map();
  b.board.sections.forEach((s, k) => {
    for (const n of b.nodes) if (n.kind === 'instance' && n.x >= s.x && n.y >= s.y && n.x + n.w <= s.x + s.w && n.y + n.h <= s.y + s.h) cardOfChip.set(n.id, k);
  });
  let left = 0;
  for (const w of b.wires.filter((x) => x.kind !== 'binding' && !x.labelled)) {
    const k = cardOfChip.get(w.from.node);
    if (k === undefined || k !== cardOfChip.get(w.to.node)) continue;
    const s = b.board.sections[k];
    if (!w.corners.every((p) => p.x >= s.x - 1 && p.x <= s.x + s.w + 1 && p.y >= s.y - 1 && p.y <= s.y + s.h + 1)) left++;
  }
  assert.equal(left, 0, 'no wire inside one card leaves its section');
});

test('a level with nothing on it is drawn: an empty slot took the whole schematic with it (the audits of 2026-12-15)', () => {
  const empty = { instances: [], connections: [] };
  for (const board of [{}, { die: true }]) {
    const drawn = layout(empty, {}, { board });
    assert.deepEqual([drawn.nodes.filter((n) => n.kind === 'instance'), drawn.wires], [[], []]);
    for (const v of Object.values(drawn.bounds)) assert.ok(Number.isFinite(v), JSON.stringify(drawn.bounds));
  }
});

test('a position no drawing reaches is let go, not routed over', () => {
  const one = { instances: [{ name: 'a', module: 'std.gain', inputs: [], outputs: [] }], connections: [] };
  const drawn = layout(one, { a: { x: 1e18, y: 0 } }, { board: {} });
  assert.ok(Math.abs(drawn.nodes.find((n) => n.name === 'a').x) < 1000);
});
