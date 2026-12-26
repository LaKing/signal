// The plane’s Engine layer: every instrument’s inside in its own rectangle, a chip’s inside in its card, and with Edit on the patches made there.
// A part of <signal-plane>’s class (ui/controls/plane.js `withParts`): `this` is the plane.

import { instrumentTitle, makeInstrumentOp } from '../../lib/plane-instruments.js';
import { CONTROL_BAND, LIFT, WIRING_BAND, fitAll, fitWidth, instrumentAt, splitDepth, toPlane, zoomAbout } from '../../lib/plane-zoom.js';
import { polylinePath } from '../../lib/plane-wiring.js';
import { engineOf } from '../../lib/plane-control.js';
import { CARD_RX, REVEAL, chipPath, engineLayout, insideOf, locateAddress, revealShare } from '../../lib/plane-engine.js';
import { addOps, bindKey, cardKey, connectOps, drawnWireKey, dropTargets, engineItems, fullAddress, outStep, pinKey, wireKey } from '../../lib/plane-engine-edit.js';
import { headPath } from '../../lib/schematic-draw.js';
import { addConnection, defaultName, instanceCount, nameError, namesOf } from '../../lib/schematic-patch.js';
import { EXPANDED, browserEntries } from '../../lib/module-browser.js';
import { projectKey } from '../../lib/schematic-palette.js';
import { levelData, loadable } from '../../lib/slot.js';
import { ModuleBrowser } from '../module-browser.js';
import { BAR_CSS } from './css.js';
import { BAR_LAYERS, CORNERS, DEEP_SCALE, INSIDES_KEPT, KEY_ZOOM, LAYER_NAME, clampTop, hide, html, opacity, plain, show, svg } from './shared.js';

export class EnginePart {
  // The Engine layer (the owner's decision of 2026-11-03): every instrument's inside in its own rectangle (ui/lib/plane-engine.js),
  // a drawing of the focused Stack like the Wiring and Control ones, in the same transform: the view never changes with the layer.

  /** Every instrument's Engine in the focused Stack (laid out and drawn once per graph, Stack layout and ownership), or null. */
  enginesNow() {
    const s = this.stacks.get(this.focused);
    if (!s?.layout || !this.graph || !this.model) return null;
    // What the Engine depends on: the packages' key (the structure, the Stack's layout, who holds what, the panel, the titles).
    const packages = this.packagesNow();
    if (!packages) return null;
    if (s.engines?.key === packages.key) return s.engines;
    const t0 = performance.now();
    const layouts = s.layout.rects.map((r) => {
      const pkg = packages.map.get(r.entry) ?? null;
      return engineLayout({ entry: r.entry, rect: { x: r.x, y: r.y, w: r.w, h: r.h }, pkg, names: pkg?.names ?? engineOf(r.entry, this.model.owner), graph: this.graph, title: instrumentTitle(r.entry, this.cards) });
    });
    s.engines = { key: packages.key, layouts, ms: performance.now() - t0 };
    this.drawEngines(s, s.engines);
    return s.engines;
  }

  /**
   * The Stack's Engine drawing: per instrument its faint frame and title and its engine package, closed (the package the
   * Wiring and Control draw, at the same place with the same pins), each with a hover title. A package is the top-level
   * chip (`s.engineChips`, `package: true`): its inside, the instrument's instances and their connections, is drawn when
   * first revealed by zoom (`renderInsides`), in its body, and fades in over it; the composites in it open the same way.
   */
  drawEngines(s, engines) {
    const root = svg('g', { transform: 'translate(-2 -2)' });
    const items = [];
    const elements = new Map();
    // The chips (the packages, then the composite cards in them) by id, the packages in order, and the insides built (`renderInsides`).
    s.engineChips = new Map();
    s.engineTopChips = [];
    s.insidesBuilt = new Set();
    // The elements a selection marks (`keyed`): the packages' pins here, each built inside's on its chip.
    s.engineKeyed = [];
    s.netMarks = { ...s.netMarks, engine: [] };
    for (const e of engines.layouts) {
      const g = svg('g', { 'data-entry': e.entry });
      const r = e.rect;
      g.append(svg('rect', { class: 'e-frame', x: r.x + 2, y: r.y + 2, width: r.w - 4, height: r.h - 4, rx: 6 }));
      g.append(svg('text', { class: 'e-title', x: r.x + 16, y: r.y + 18 }, `${String(e.title).toUpperCase()}${e.cards.length ? '' : ' · NO ENGINE'}`));
      if (e.pkg) {
        const drawn = this.drawPackage(e.pkg, 'engine', `${e.title}’s audio engine${e.cards.length ? `: ${e.cards.length} instance${e.cards.length === 1 ? '' : 's'}; zoom in to see its inside` : ': no instances'}`);
        // The plain body, where the inside will show, fading out as it comes in.
        const plain = svg('rect', { class: 'e-plain', x: e.area.x, y: e.area.y, width: e.area.w, height: e.area.h, rx: 3 });
        drawn.g.insertBefore(plain, drawn.labels);
        s.netMarks.engine.push(...drawn.marks);
        // A pin marks the connection crossing the instrument's edge there (the inside's edge, `engineItems`' e-edge).
        for (const p of e.edges) {
          const pin = drawn.pins.get(`port ${p.side} ${p.address}`);
          if (pin) this.keyed(pin, p.side === 'in' ? wireKey(p.from, p.address) : wireKey(p.address, p.to), s.engineKeyed);
        }
        const chip = { id: e.card.id, entry: e.entry, card: e.card, pins: [], scale: e.scale, address: '', element: drawn.g, before: drawn.labels, plain, labels: drawn.labels, parent: null, children: [], laid: e, group: null, package: true };
        s.engineChips.set(chip.id, chip);
        s.engineTopChips.push(chip);
        g.append(drawn.g);
        elements.set(`${e.entry}|${e.card.id}`, drawn.g);
        items.push({ id: `${e.entry}|${e.card.id}`, ...e.frame });
      }
      root.append(g);
    }
    s.engineSvg.replaceChildren(root);
    s.engineItems = items;
    s.engineElements = elements;
    s.engineShown = null;
  }

  /**
   * One level of an Engine drawn into `g` (`layLevel`'s, plane units): its wires, its cards and their pins, each with a hover
   * title. `parent`: the chip it is the inside of (an instrument's package: the project's top level, its addresses as they
   * are; a composite card: its composite's level). Each composite card is registered as a chip (`s.engineChips`): its plain
   * body shows until its inside, laid out and drawn when first revealed (`renderInsides`), fades in over it. The lines are
   * drawn at the level's scale (no `non-scaling-stroke` inside a chip: the same width in every engine, whatever it makes of
   * the stage's CSS transform).
   */
  drawLevel(s, g, laid, { entry, parent }) {
    const k = laid.scale;
    // Inside a package: the instrument's instances, top-level instances; inside a composite card: its composite's.
    const top = Boolean(parent.package);
    const prefix = top ? '' : parent.address;
    // A line's width at this level: at its scale.
    const line = (width) => ({ style: `stroke-width: ${+(width * k).toPrecision(4)}` });
    // An address as the person knows it: inside the chip /synth, `fenv.gate` is /synth/fenv.gate and its input `gate` /synth.gate.
    const full = (a) => fullAddress(prefix, a);
    const keyed = (parent.keyed = []);
    const edgeNote = top ? ', through the instrument’s edge' : `, through ${parent.card.name}’s edge`;
    const wires = svg('g', { class: 'e-wires' });
    for (const w of laid.wires) {
      const path = this.keyed(svg('path', { class: `e-wire k-${w.kind}`, d: polylinePath(w.points, 6 * k, CORNERS), ...line(2) }), drawnWireKey(full(w.from), full(w.to)), keyed);
      path.append(svg('title', {}, `${full(w.from)} → ${full(w.to)} (${w.kind})${w.edge ? edgeNote : ''}`));
      wires.append(path);
      for (const j of w.junctions) wires.append(svg('circle', { class: `e-junction k-${w.kind}`, cx: j.x, cy: j.y, r: 3 * k }));
    }
    // The control signal: in a package each bound parameter wired from the connector into its pin, inside a chip from the chip's pin.
    for (const b of laid.binds ?? []) {
      const key = bindKey(full(b.address));
      const title = top ? `${b.address}: its control at the Control layer, through the package’s connector` : `${full(b.address)}: ${parent.card.name}’s parameter ${b.export ?? ''} (${parent.address}.${b.export ?? ''}), set by its control`;
      const path = this.keyed(svg('path', { class: 'e-wire e-bind', d: polylinePath(b.points, 6 * k, CORNERS), ...line(1.5) }), key, keyed);
      path.append(svg('title', {}, title));
      wires.append(path);
      for (const j of b.junctions ?? []) wires.append(svg('circle', { class: 'e-junction e-bind-dot', cx: j.x, cy: j.y, r: 3 * k }));
    }
    g.append(wires);
    const composites = new Map();
    for (const c of laid.cards) {
      const card = svg('g', { class: `e-node${c.composite ? ' composite' : ''}`, 'data-name': c.name });
      card.append(this.keyed(svg('rect', { class: `e-card${c.composite ? ' composite' : ''}`, x: c.x, y: c.y, width: c.w, height: c.h, rx: CARD_RX * k, ...line(c.composite ? 2 : 1.5) }), cardKey(`${prefix}/${c.name}`), keyed));
      // The header band inset by half the card's edge, as the schematic's cards.
      card.append(svg('path', { class: 'e-head', d: headPath({ x: c.head.x + 0.75 * k, y: c.head.y + 0.75 * k, width: c.head.w - 1.5 * k, height: c.head.h - 0.75 * k }, Math.max(0, (CARD_RX - 0.75) * k)) }));
      card.append(svg('text', { class: 'e-name', x: c.x + 8 * k, y: c.y + 14 * k, 'font-size': 12 * k }, c.name));
      card.append(svg('text', { class: 'e-module', x: c.x + 8 * k, y: c.y + 26 * k, 'font-size': 9.5 * k }, c.module));
      const address = `${prefix}/${c.name}`;
      const count = c.composite ? (this.graph?.composites?.[c.module]?.instances?.length ?? 0) : 0;
      card.append(svg('title', {}, `${address}: ${c.module}${c.composite ? ` (a chip of ${count} instances: zoom in to see its inside; its context menu shows it whole)` : ''}`));
      if (c.composite) {
        // The plain body: a faint panel where the inside will show, fading out as it comes in.
        const plain = svg('rect', { class: 'e-plain', x: c.body.x, y: c.body.y, width: c.body.w, height: c.body.h, rx: 3 * k });
        card.append(plain);
        const id = top ? c.id : `${parent.id}/${c.id}`;
        card.dataset.chip = id;
        const chip = { id, entry, card: c, pins: laid.pins, scale: k, address, element: card, plain, labels: svg('g', { class: 'e-chip-labels' }), parent, children: [], laid: undefined, group: null };
        composites.set(c.id, chip);
        s.engineChips.set(id, chip);
        parent.children.push(chip);
      }
      g.append(card);
    }
    for (const p of laid.pins) {
      const dot = this.keyed(svg('circle', { class: `e-pin k-${p.kind}${p.connected ? ' connected' : ''}${p.bind ? ' e-bind-pin' : ''}`, cx: p.x, cy: p.y, r: 3 * k, ...line(1.5) }), pinKey(p.side, full(p.address)), keyed);
      dot.append(svg('title', {}, `${full(p.address)} (${p.parameter ? `a parameter${p.bind ? ' its control sets' : p.connected ? ' a connection drives' : ''}` : `${p.kind} ${p.side === 'in' ? 'input' : 'output'}`})`));
      // A chip's pin labels fade out as its inside comes in (the owner's look, 2026-11-03: they grew over it), kept legible by a halo till then.
      const chip = composites.get(p.card);
      const label = svg('text', { class: `e-pin-label${chip ? ' halo' : ''}`, x: p.side === 'in' ? p.x + 6 * k : p.x - 6 * k, y: p.y + 3 * k, 'font-size': 9 * k, 'text-anchor': p.side === 'in' ? 'start' : 'end', ...(chip ? { 'stroke-width': 2.5 * k } : {}) }, p.name);
      g.append(dot);
      if (chip) chip.labels.append(label);
      else g.append(label);
    }
    // Inside a chip, its pins' names at the inside's scale by its edges (the chip's own labels fade out as its inside comes in).
    for (const n of laid.names ?? []) {
      const left = n.side === 'in';
      g.append(svg('text', { class: 'e-pin-label halo e-inherited', x: left ? n.x + 4 * k : n.x - 4 * k, y: n.y - 2.5 * k, 'font-size': 8 * k, 'text-anchor': left ? 'start' : 'end', 'stroke-width': 2.5 * k }, n.text));
    }
    for (const chip of composites.values()) g.append(chip.labels);
  }

  /** An Engine element marked with `key` (what a selection of it marks, `selectionKeys`), kept in `list`, selected now if it is. */
  keyed(element, key, list) {
    // One element may stand for several connections (a package's pin of a fan-out): each of its keys marks it.
    if (element.planeKeys) element.planeKeys.push(key);
    else {
      element.planeKeys = [key];
      element.setAttribute('data-key', key);
      list.push(element);
    }
    if (this.selKeys?.has(key)) element.classList.add('selected');
    return element;
  }

  /**
   * The Engine's hit items now (`engineItems`'): each revealed chip's inside (revealed enough to take the pointer, its chips
   * around it too), outer first (a package's, the instrument's instances at the project's top level, then the composites in
   * it): a deeper card lies over the chip's. A closed package has none: the press is its instrument's empty space.
   */
  engineHitItems(s) {
    const items = [];
    const revealed = new Set();
    const visit = (chip) => {
      if (!chip.hit || !chip.laid || !chip.group?.parentNode) return;
      revealed.add(chip.id);
      chip.items ??= chip.package ? engineItems(chip.laid, { entry: chip.entry }) : engineItems(chip.laid, { entry: chip.entry, level: chip.card.module, prefix: chip.address, chip: chip.id });
      items.push(...chip.items);
      for (const child of chip.children) visit(child);
    };
    for (const chip of s.engineTopChips ?? []) visit(chip);
    return { items, revealed };
  }

  renderEngine(fades) {
    const s = this.stacks.get(this.focused);
    if (!s) return;
    if (!(fades.deep > 0)) return hide(s.engineSvg);
    const engines = this.enginesNow();
    if (!engines) return hide(s.engineSvg);
    show(s.engineSvg);
    opacity(s.engineSvg, fades.deep);
    this.cull(s, s.engineItems, s.engineElements, 'engineShown');
    this.renderInsides(s);
  }

  /** A chip's inside laid out (`insideOf`), once: kept on the chip, which lives as long as the Engine's layout (its key: the graph, the Stack's layout, who holds what). */
  insideFor(chip) {
    if (chip.laid === undefined) chip.laid = insideOf({ graph: this.graph, card: chip.card, pins: chip.pins, scale: chip.scale });
    return chip.laid;
  }

  /**
   * The chips' insides by zoom (no layout read, no layout per frame): a chip on the stage whose body is wide enough on screen
   * (`revealShare`) has its inside laid out and drawn once, kept, and put in its card at that opacity while its plain body fades out;
   * recursively, the chips inside it. The others' insides are taken out of the document (a few kept built, INSIDES_KEPT), so
   * what is drawn stays bounded by what is on the stage.
   */
  renderInsides(s) {
    const rect = this.focusRect();
    if (!rect || !s.engineTopChips) return;
    const v = this.view;
    const margin = 24;
    const wanted = new Set();
    const visit = (chip) => {
      const c = chip.card;
      const share = revealShare(c.body.w * v.k, c.reveal);
      const x = (rect.x + c.x) * v.k + v.x;
      const y = (rect.y + c.y) * v.k + v.y;
      const on = share > 0 && x < this.viewport.w + margin && x + c.w * v.k > -margin && y < this.viewport.h + margin && y + c.h * v.k > -margin;
      opacity(chip.plain, on ? 1 - share : 1);
      opacity(chip.labels, on ? 1 - share : 1);
      chip.hit = false;
      if (!on || !this.insideFor(chip)) return;
      if (!chip.group) {
        chip.group = svg('g', { class: 'e-inside' });
        this.drawLevel(s, chip.group, chip.laid, { entry: chip.entry, parent: chip });
      }
      // Kept in order of use: the least recently drawn are dropped first.
      s.insidesBuilt.delete(chip);
      s.insidesBuilt.add(chip);
      wanted.add(chip);
      // Under the card's own pins and labels (drawn after the cards; a package's in its group, `before`), over its body.
      if (chip.group.parentNode !== chip.element) chip.element.insertBefore(chip.group, chip.before ?? null);
      opacity(chip.group, share);
      // A faint inside takes no pointer: the chip's card under it keeps its hover title and its menu.
      const faint = share < 0.5;
      if (chip.group.hasAttribute('data-faint') !== faint) chip.group.toggleAttribute('data-faint', faint);
      // Hit-tested (selection, editing) as it takes the pointer: only revealed enough (`engineHitItems`).
      chip.hit = !faint;
      for (const child of chip.children) visit(child);
    };
    for (const chip of s.engineTopChips) visit(chip);
    let spare = s.insidesBuilt.size - wanted.size;
    for (const chip of [...s.insidesBuilt]) {
      if (wanted.has(chip)) continue;
      if (chip.group?.parentNode) chip.group.remove();
      if (spare > INSIDES_KEPT && s.insidesBuilt.has(chip)) spare -= this.dropInside(s, chip);
    }
  }

  /** A chip's inside dropped (built again when next revealed), with the chips inside it; how many built insides that dropped. */
  dropInside(s, chip) {
    let dropped = s.insidesBuilt.delete(chip) ? 1 : 0;
    chip.keyed = null;
    chip.items = null;
    for (const child of chip.children) {
      dropped += this.dropInside(s, child);
      s.engineChips.delete(child.id);
    }
    chip.children = [];
    chip.group = null;
    return dropped;
  }

  /** The chips the view is inside (`chipPath`, from the laid-out packages and cards, no DOM): the stage's centre in a fully revealed chip's body, deeper and deeper; a package first. */
  chipsNow() {
    const s = this.stacks.get(this.focused);
    const rect = this.focusRect();
    if (this.level() !== 'engine' || !s?.engines || !s.engineChips || !rect || !this.viewport.w) return [];
    const p = toPlane(this.view, { x: this.viewport.w / 2, y: this.viewport.h / 2 });
    const cards = s.engines.layouts.map((e) => e.card);
    const path = chipPath(cards, { x: p.x - rect.x, y: p.y - rect.y }, this.view.k, (card, id) => {
      const chip = s.engineChips.get(id);
      return chip ? this.insideFor(chip) : null;
    });
    return path.map((step) => s.engineChips.get(step.id));
  }

  /** The view travels to show a chip (`part`: its `body`, the Layer N buttons; else the whole card, Show Chip). */
  showChip(chip, part = null, maxK = Infinity) {
    const rect = this.focusRect();
    const fit = this.fitK();
    if (!chip || !rect || !fit) return;
    const r = part === 'body' ? chip.card.body : chip.card;
    const target = { x: rect.x + r.x, y: rect.y + r.y, w: r.w, h: r.h };
    let k = fitAll(target, this.viewport).k;
    // A package's inside is whole only past its reveal width: inside it (Layer 1), never short of it.
    if (part === 'body' && chip.card.reveal) k = Math.max(k, (chip.card.reveal[1] + 1) / Math.max(1e-9, chip.card.body.w));
    if (!this.layer) {
      // The coupled zoom: the chip's instrument is the opened one, and the view stays at the Engine (never above its band's end).
      if (this.opened !== chip.entry) {
        this.opened = chip.entry;
        this.barKey = null;
      }
      k = Math.max(k, fit * splitDepth(this.engineBandNow()[1]).r);
    }
    this.travel(this.viewAround(target, Math.min(k, fit * DEEP_SCALE, maxK)), this.layer ? 0 : LIFT);
  }

  /** Zoomed to an address at the Engine (a sidebar's link): its card a part of the stage, inside its chips revealed. */
  showAddress(address) {
    const found = locateAddress(this.enginesNow()?.layouts, this.graph, address);
    if (!found) return this.say(`${address}: not in this Stack’s engines`);
    // At a chosen layer, the Engine chosen; with the coupled zoom, `showChip` zooms into the Engine's band.
    if (this.layer && this.layer !== 'engine') this.chooseLayer('engine');
    // The card a third of the stage, so that its pins read and its neighbours show.
    const r = found.rect;
    const pad = { x: r.x - r.w, y: r.y - r.h, w: r.w * 3, h: r.h * 3 };
    this.showChip({ card: pad, entry: found.entry });
  }

  /** The view at scale `k` with plane rectangle `r`'s centre at the stage's centre. */
  viewAround(r, k) {
    return { k, x: this.viewport.w / 2 - (r.x + r.w / 2) * k, y: this.viewport.h / 2 - (r.y + r.h / 2) * k };
  }

  /** A chip by its id now (the bar's buttons look it up when clicked: a layout since may have replaced the chip). */
  chipById(id) {
    return this.stacks.get(this.focused)?.engineChips?.get(id) ?? null;
  }

  /** Docks the level bar (the breadcrumb, the zoom, Edit layout) in `host`, such as the app's toolbar, with its styles. */
  dockBar(host) {
    this.barDock = host;
    if (!this.bar) return;
    const root = host.shadowRoot ?? host.attachShadow({ mode: 'open' });
    root.replaceChildren(html('style', { textContent: BAR_CSS }), this.bar);
    this.bar.classList.add('docked');
  }

  /** The bar: the layers (with, inside chips at the Engine, a Layer N button per chip, `chips` outermost first), the zoom, the lock, Edit. */
  renderBar(level, r, chips = []) {
    const instruments = this.instrumentRects().length > 0;
    // The Engine's Edit is the Engine's: another layer leaves it.
    if (this.engineEdit && level !== 'engine') this.leaveEngineEdit();
    const key = `${level}|${this.focused}|${this.opened}|${instruments}|${Boolean(this.editing)}|${this.engineEdit}|${chips.map((c) => c.id).join(' ')}`;
    if (key !== this.barKey) {
      this.barKey = key;
      // Every layer is a button, the shown one marked: a click goes there (the owner's, 2026-11-01).
      const layers = html('div', { className: 'layers', role: 'group', ariaLabel: 'Layers' });
      for (const [id, label] of BAR_LAYERS) {
        const b = html('button', { type: 'button', className: 'layer', textContent: label, title: this.layerTitle(id) });
        const deeper = id === 'engine' && chips.length > 0;
        const here = (id === level && !deeper) || (id === 'stack' && level === 'setup');
        b.setAttribute('aria-current', String(here));
        b.disabled = id !== 'stack' && (!this.focused || ((id === 'control' || id === 'engine') && !instruments));
        // Inside a package, Engine travels back out to the instrument whole.
        if (deeper) {
          const outer = chips[0].id;
          b.addEventListener('click', () => this.outOfChips(this.chipById(outer)));
        }
        else if (!here) b.addEventListener('click', () => this.goTo(id === 'stack' && !this.focused ? 'setup' : id));
        layers.append(b);
      }
      // Inside chips (derived from the view): Layer 1 inside an instrument's engine package, Layer 2 inside a composite in it, …;
      // the deepest marked; a click fits that chip's body on the stage.
      chips.forEach((chip, i) => {
        const deepest = i === chips.length - 1;
        const inside = chip.package ? `${chip.card.name}’s engine package` : `${chip.card.name} (${chip.address})`;
        const b = html('button', { type: 'button', className: 'layer', textContent: `Layer ${i + 1}`, title: `Layer ${i + 1}: inside ${inside}` });
        b.setAttribute('aria-current', String(deepest));
        const id = chip.id;
        b.addEventListener('click', () => this.showChip(this.chipById(id), 'body'));
        layers.append(b);
      });
      this.levelText = html('span', { className: 'level' });
      const zoom = html('span', { className: 'zoom' });
      const step = (text, factor, title) => {
        const b = html('button', { type: 'button', textContent: text, title });
        b.addEventListener('click', () => this.zoomBy(factor, { x: this.viewport.w / 2, y: this.viewport.h / 2 }));
        return b;
      };
      zoom.append(step('−', 1 / KEY_ZOOM, 'Zoom out'), this.levelText, step('+', KEY_ZOOM, 'Zoom in'));
      // One Edit switch: it edits the shown layer's arrangement (built for the Stack: its front panels' layout).
      const edit = html('button', { type: 'button', className: 'edit-layout', textContent: 'Edit' });
      edit.disabled = level !== 'stack' && level !== 'engine';
      edit.title =
        level === 'stack'
          ? 'Edit: arrange the front panels, written to ui/main.html (again to leave it)'
          : level === 'engine'
            ? 'Edit the Engine: drag from a pin to connect, Delete removes, the menu adds a module; each edit a patch of the project’s files, undoable (again to leave it)'
            : `Edit at the ${LAYER_NAME[level]} layer: not built yet`;
      edit.setAttribute('aria-pressed', String(level === 'engine' ? Boolean(this.engineEdit) : Boolean(this.editing)));
      edit.addEventListener('click', () => {
        if (level === 'engine') this.toggleEngineEdit();
        else if (this.editing) this.closeEditLayout();
        else this.editLayout();
      });
      this.editButton = edit;
      // The zoom lock: the wheel scrolls up and down; the − and + buttons still zoom.
      const lock = html('button', { type: 'button', className: 'zoom-lock', title: 'Zoom lock: the wheel scrolls up and down, the mouse zooms nothing (− and + still do); a double right click toggles it' });
      lock.innerHTML = '<svg viewBox="0 0 16 16" aria-hidden="true"><circle cx="6.5" cy="6.5" r="4.5"/><path d="M10 10l4.5 4.5"/><path d="M4.5 6.5h4"/></svg>';
      lock.setAttribute('aria-pressed', String(this.zoomLock));
      lock.addEventListener('click', () => this.toggleZoomLock());
      this.zoomLockButton = lock;
      this.bar.replaceChildren(layers, zoom, lock, edit);
    }
    const text = `${r ? r.toFixed(2) : '0'}×`;
    if (this.levelText.textContent !== text) this.levelText.textContent = text;
  }

  /** From inside a chip back out to the Engine of its instrument, whole on the stage (chosen layer), or at the engine band's end (coupled zoom). */
  outOfChips(chip) {
    if (!chip) return;
    if (this.layer) return this.fitOnScreen(this.focused, chip.entry);
    // The coupled zoom: at the engine band's end, the instrument's centre at the stage's (computed outright: deep inside a
    // chip the instrument's centre is far off the stage, and a zoom about it would keep it there).
    const r = this.instrumentRects().find((x) => x.entry === chip.entry);
    const fit = this.fitK();
    if (!r || !fit) return;
    this.opened = chip.entry;
    this.barKey = null;
    const to = this.viewAround(r, fit * splitDepth(this.engineBandNow()[1]).r);
    this.travel({ ...to, ...clampTop(to, this.focusRect(), this.viewport) }, LIFT);
  }

  /** Escape inside chips: out one chip level (the parent chip's body fitted, or from the outermost its instrument whole); whether it was inside one. */
  outOneChip() {
    const chips = this.chipsNow();
    const step = outStep(chips);
    if (!step) return false;
    // Never so close that the chip left is still entered (its body under the full reveal's width), or Escape would repeat itself.
    const left = chips.at(-1).card;
    const cap = ((left.reveal?.[1] ?? REVEAL[1]) - 1) / Math.max(1e-9, left.body.w);
    if (step.chip) return this.showChip(step.chip, step.part, cap), true;
    const r = this.instrumentRects().find((x) => x.entry === step.instrument.entry);
    if (this.layer && r && fitAll(r, this.viewport).k > cap) {
      this.opened = step.instrument.entry;
      this.barKey = null;
      this.travel(this.viewAround(r, cap), 0);
    } else this.outOfChips(step.instrument);
    return true;
  }

  /** A layer button's title: what it shows. */
  layerTitle(id) {
    if (id === 'setup') return 'Project: the whole project, its Stacks and devices';
    if (id === 'stack') return this.focused ? `Stack ${this.focused}: its instruments' front panels` : 'Stack: the whole project, its Stacks and devices';
    if (id === 'wiring') return 'Wiring: the cables between the instruments';
    const name = this.opened ? instrumentTitle(this.opened, this.cards) : 'the instrument in the middle';
    return id === 'control' ? `Control: ${name}'s bindings and automation` : 'Engine: every instrument’s engine package, in its place; zoom into one to see its inside (Layer 1), into a composite in it (Layer 2), …';
  }

  /** Goes to a layer from wherever the view is (a layer button). */
  goTo(level) {
    if (this.layer) return this.chooseLayer(level);
    const rect = this.focusRect();
    const here = this.level();
    if (level === 'setup') return this.fitSetup();
    if (!rect) return;
    if (level === 'stack') return this.focusStack(this.focused);
    // Wiring, Control and Engine are depths of the focused Stack: from its fit (keeping its scroll when already in it).
    this.settleTravel();
    const base = here === 'setup' ? fitWidth(rect, this.viewport, null) : fitWidth(rect, this.viewport, this.view);
    const centre = { x: this.viewport.w / 2, y: this.viewport.h / 2 };
    if (level === 'wiring') {
      const { to, lift } = this.depthView(WIRING_BAND[1], base, centre);
      return this.travel(to, lift);
    }
    const rects = this.instrumentRects();
    const atCentre = instrumentAt(rects, toPlane(base, centre));
    const opened = rects.find((r) => r.entry === this.opened) ?? rects.find((r) => r.entry === atCentre) ?? rects[0];
    if (!opened) return;
    this.opened = opened.entry;
    this.barKey = null;
    const at = { x: base.x + (opened.x + opened.w / 2) * base.k, y: base.y + (opened.y + opened.h / 2) * base.k };
    const control = this.depthView(CONTROL_BAND[1], base, at);
    if (level === 'control') return this.travel(control.to, control.lift);
    // The Engine: from the instrument's Control plane, on into its rectangle.
    this.stopTravel();
    this.view = control.to;
    this.lift = control.lift;
    this.render();
    this.enterEngine();
  }

  /** The layer chosen alone (`zoomPicksLayer` false): the view stays where it is; Control and the Engine open the instrument in the middle (or the last opened). */
  chooseLayer(level) {
    if (level === this.layer) return;
    // Into Control or the Engine from above: the instrument in the middle of the stage opens (else the one opened, else the first).
    const above = this.layer !== 'control' && this.layer !== 'engine';
    if ((level === 'control' || level === 'engine') && (above || !this.instrumentRects().some((r) => r.entry === this.opened))) {
      const rects = this.instrumentRects();
      const centre = toPlane(this.view, { x: this.viewport.w / 2, y: this.viewport.h / 2 });
      const known = rects.some((r) => r.entry === this.opened) ? this.opened : null;
      this.opened = instrumentAt(rects, centre) ?? known ?? rects[0]?.entry ?? null;
    }
    if (this.editing && level !== 'stack') this.closeEditLayout();
    this.layer = level;
    this.barKey = null;
    this.render();
  }

  /** The view at depth `z` (`depthOf`) zoomed from `base` about `at` (stage pixels), its top kept in the Stack. */
  depthView(z, base, at) {
    const fit = this.fitK();
    const { r, lift } = splitDepth(z);
    let to = zoomAbout(base, (fit * r) / base.k, at, fit, this.engineBandNow()[1]);
    to = { ...to, ...clampTop(to, this.focusRect(), this.viewport) };
    return { to, lift };
  }

  // The Engine's edits (step 3, the owner's request of 2026-11-03), with the bar's Edit on: every one a `patch` at its level,
  // as the schematic's editor writes them (ui/lib/plane-engine-edit.js): the instrument's level is the project's top level,
  // a chip's inside its composite's level (the project's composite definition: every instance of it).

  /** Whether the Engine is edited now: the bar's Edit on, at the Engine. */
  engineEditing() {
    return Boolean(this.engineEdit) && this.level() === 'engine';
  }

  /** The bar's Edit at the Engine, on or off. */
  toggleEngineEdit(on = !this.engineEdit) {
    if (!on) this.leaveEngineEdit();
    else {
      this.engineEdit = true;
      this.barKey = null;
      this.stage?.toggleAttribute?.('data-engine-edit', true);
    }
    this.say(on ? 'Edit at the Engine: drag from a pin to a pin or a card to connect, Delete removes the selection, the menu adds a module' : '');
    this.render();
  }

  /** Edit at the Engine left (the switch, or another layer shown): no chooser or browser of it stays open. */
  leaveEngineEdit() {
    this.engineEdit = false;
    this.barKey = null;
    this.stage?.toggleAttribute?.('data-engine-edit', false);
    this.closeChooser();
    this.addBrowser?.close();
  }

  /** Writes an Engine edit (`{level, ops, what}` or `{error}`), saying what it reaches inside a chip. */
  writeEngine(edit) {
    if (!edit || edit.error) {
      if (edit?.error) this.say(edit.error);
      return Promise.resolve(false);
    }
    return this.writePatch(edit.ops, edit.what, 0, edit.level);
  }

  /** ADR 0051 §5: Make instrument on the card instrument `entry`: a `slot.make` patch, undoable like any. */
  makeInstrument(entry) {
    const made = makeInstrumentOp(entry, this.model?.owner, this.graph?.top?.instances ?? [], instrumentTitle(entry, this.model?.cards ?? []));
    if (made.error) return this.say(`Not made: ${made.error}`);
    return this.writePatch([made.op], `Make Instrument ${made.slot} of ${made.instances.join(', ')}`, 0, '');
  }

  /**
   * A folder for `purpose` (`export`: where to save, named `name`;
   * `import`: a project's), from Signal.app's own chooser (`folder.choose`,
   * answered with a `signal-folder` event), else asked for as a path (a
   * browser). Resolves to an absolute path, or null.
   */
  chooseFolder(purpose, name = '') {
    if (this.cardChannel) {
      return new Promise((resolve) => {
        const id = `folder-${++this.folderAsks}`;
        const told = (event) => {
          if (event.detail?.id !== id) return;
          globalThis.removeEventListener('signal-folder', told);
          resolve(event.detail.path ?? null);
        };
        globalThis.addEventListener('signal-folder', told);
        this.cardChannel({ type: 'folder.choose', purpose, name, id });
      });
    }
    const asked = globalThis.prompt?.(purpose === 'export' ? `Save ${name} as a project in the folder (an absolute path):` : 'The project folder to import (an absolute path):', '');
    return Promise.resolve(asked || null);
  }

  /** ADR 0051 §10: slot instrument `slot` saved as a project of its own in a chosen folder. */
  async exportInstrument(slot) {
    const path = await this.chooseFolder('export', slot);
    if (!path) return;
    try {
      const reply = await this.connection.request({ type: 'slot.export', slot, path });
      this.say(`Saved ${slot} as a project: ${reply.path}`);
    } catch (error) {
      this.say(`Not saved: ${error?.message ?? error}`);
    }
  }

  /** ADR 0051 §10: a chosen project linked as a new slot instrument (one patch, undoable). */
  async importInstrument() {
    const path = await this.chooseFolder('import');
    if (!path) return;
    try {
      const reply = await this.connection.request({ type: 'slot.import', path });
      await this.writePatch([reply.op], `Import ${reply.name} (${reply.op.load})`, 0, '');
    } catch (error) {
      this.say(`Not imported: ${error?.message ?? error}`);
    }
  }

  /** ADR 0051 §10: Stack `stack` saved as a project of its own in a chosen folder. */
  async exportStack(stack) {
    const path = await this.chooseFolder('export', stack);
    if (!path) return;
    try {
      const reply = await this.connection.request({ type: 'stack.export', stack, path });
      this.say(`Saved the Stack ${stack} as a project: ${reply.path}`);
    } catch (error) {
      this.say(`Not saved: ${error?.message ?? error}`);
    }
  }

  /** ADR 0051 §10: a chosen Stack project copied in as a new Stack. */
  async importStack() {
    const path = await this.chooseFolder('import');
    if (!path) return;
    const base = this.session.bases.get('');
    if (!base) return this.say('Not imported: project.toml is not known yet');
    try {
      const reply = await this.connection.request({ type: 'stack.import', path, base });
      this.say(`Imported the Stack ${reply.stack}`);
    } catch (error) {
      this.say(`Not imported: ${error?.message ?? error}`);
    }
  }

  /** ADR 0051 §10: the project slot `slot` links copied in as its own inside (`vendor --slot`). */
  async copyInstrument(slot) {
    const base = this.session.bases.get('');
    if (!base) return this.say('Not copied: project.toml is not known yet');
    try {
      const reply = await this.connection.request({ type: 'vendor', slot, base });
      this.say(`${slot} holds its own copy now (${(reply.copied ?? []).length} files)`);
    } catch (error) {
      this.say(`Not copied: ${error?.message ?? error}`);
    }
  }

  /** The file a level's patch writes, as the person reads it. */
  levelFile(level) {
    if (!level) return 'project.toml';
    const count = instanceCount(this.graph, level);
    return `composites/${level}.toml, ${count === 1 ? 'its one instance' : `every one of its ${count} instances`}`;
  }

  /** A wire from Engine pin `from` dropped on `to` (a pin: connected; a card of its level: a chooser of what fits there). */
  dropEngineWire(from, to, at) {
    if (to?.kind === 'e-pin') return this.writeEngine(connectOps(from, to));
    if (to?.kind === 'e-card' && to.name !== from.card) {
      if (to.chip !== from.chip) return this.say(`Not connected: ${to.address} is at another level than ${from.address}`);
      const options = dropTargets(levelData(this.graph, from.patchLevel), from, to);
      const title = from.side === 'out' ? `Connect ${from.address} to ${to.address}:` : `Into ${from.address} from ${to.address}:`;
      return this.openChooser(title, options.map((o) => ({ text: o.text, act: () => this.writeEngine({ level: from.patchLevel, ops: [addConnection(o.from, o.to)], what: `${fullAddress(from.prefix, o.from)} → ${fullAddress(from.prefix, o.to)}` }) })), at);
    }
    this.say('Not connected: drop the wire on a pin, or on a card of the same level');
  }

  /** Add module… at an Engine's empty space (`target`: `engineTarget`'s `e-space`): the schematic's Add module browser, then one patch. */
  openAddModule(target) {
    if (!this.engineEditing() || target?.kind !== 'e-space') return;
    if (!this.addBrowser) {
      this.addBrowser = new ModuleBrowser({
        add: (module, name) => this.addModule(module, name),
        closed: () => {
          this.placing = null;
          this.focus?.({ preventScroll: true });
        },
        graph: () => this.graph,
        defaultName: (module) => (this.placing ? defaultName(module, this.placing.names) : ''),
      });
      this.shadowRoot.append(this.addBrowser.build(EXPANDED));
    }
    this.placing = { target, names: namesOf(levelData(this.graph, target.patchLevel)) };
    const where = target.chip ? `inside ${target.prefix} (${this.levelFile(target.patchLevel)})` : `in ${instrumentTitle(target.entry, this.cards)}`;
    // The types asked once per state of the project's files (`graph.files`), as the schematic's editor asks them.
    const key = this.graph?.files ? `${projectKey(this.graph)}\n${JSON.stringify(this.graph.files)}` : null;
    const known = key !== null && this.modulesKnown?.key === key ? loadable(this.modulesKnown.entries) : null;
    this.addBrowser.open({ where, entries: known });
    if (known) return;
    const placing = this.placing;
    this.connection?.request?.({ type: 'modules', inside: true }).then(
      (modules) => {
        const entries = browserEntries(modules);
        this.modulesKnown = { key, entries };
        if (this.placing === placing) this.addBrowser.setEntries(loadable(entries));
      },
      (error) => {
        if (this.placing === placing) this.addBrowser.failed(error.message);
      },
    );
  }

  /** The browser's Add: an error text when the name is refused, else null (written; at an instrument's level kept in it until it is connected). */
  addModule(module, name) {
    const placing = this.placing;
    if (!placing || !module) return null;
    const error = nameError(name, placing.names);
    if (error) return error;
    this.placing = null;
    this.addBrowser.close();
    const { target } = placing;
    // An instance with no control and no connection is in no instrument (`assignInstruments`): this page keeps it in the one it was added to.
    if (!target.chip) this.placed.set(name, { entry: target.entry, seen: false });
    this.writeEngine(addOps(target, module, name)).then((ok) => {
      if (!ok && !target.chip && this.placed.get(name)?.entry === target.entry) this.placed.delete(name);
    });
    return null;
  }
}
