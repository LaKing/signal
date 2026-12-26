// <signal-plane>: the Signal Project, one infinite plane (ADR 0051 phase
// 1). The zoom and the focused Stack decide the level (ui/lib/plane-zoom.js):
//   - **Setup**: every Stack as its column of live front panels, in
//     miniature; this machine's audio peripherals from the Setup and the
//     device inventory (`setup.get`, `setup.devices`), in our signal
//     direction; the role endpoints (`main`, and every device slot's role,
//     ADR 0038) on the channels their role is bound to, and the cables from
//     the Stacks' edge pins to them (ui/lib/plane-peripherals.js). A cable
//     is dragged (ADR 0051 §3, §9): from a Stack's out pin onto a device
//     port it creates the connection (and, on free channels, a new device
//     slot and its role's binding); its device end onto another port moves
//     only the binding (`device.route`; Shift: this project only,
//     devices.local.toml); dropped on the empty plane, its connection goes;
//   - **Stack**: a click on a Stack's header, Enter, or zooming until it
//     fills the stage fits its width; the wheel then scrolls it vertically,
//     and the Setup's cables, peripherals and other Stacks fade to SURROUND.
//     Here the bar's Edit layout (and a front panel's context menu) opens
//     the project's panel page in Edit layout over the plane (ADR 0051 §6,
//     §9), and in Signal.app a front panel's card menu moves its card to
//     another window or a new panel window (ADR 0032; ui/app/lib/cards.js
//     `connectPlaneCards`), a card another window holds drawn as a
//     placeholder;
//   - **Wiring** (phase 2): zooming on at the Stack's fit, in the wiring
//     band (WIRING_BAND, in depth: the view deepens by LIFT at the fit's
//     scale, so the whole width stays on stage), a cross-fade in place to
//     the back of the rack: each
//     instrument a box in its own rectangle, its ports derived from the
//     connections that cross it, the cables between instruments in channels
//     and rails (ui/lib/plane-wiring.js). Patch cables are edited here
//     (`patch`). ADR 0047's single top-level board under the Stack is
//     retired (ADR 0051 §12);
//   - **Control**: zooming on, the instrument under the zoom point opens
//     into its Control plane, the sheet under its front panel: its live
//     controls where the panel has them (x-ray), its engine as one package
//     (the cube), binding legs into it, automation and external control
//     cables landing on the controls, the inner values beside them
//     (ui/lib/plane-control.js); the other instruments fade to SURROUND.
//     Automation (`patch`) and binds (`panel.write`) are edited here;
//   - **Engine** (the owner's decision of 2026-11-03): every instrument's
//     inside drawn in its own rectangle, in place, as a layer of the plane
//     like the others (ui/lib/plane-engine.js): its instances as cards, their
//     ports as pins, the signal connections between them and through the
//     instrument's edge; no parameter legs or controls (the Control
//     layer's). The front panels, Wiring and Control drawings fade out and
//     each instrument's rectangle stays as a faint frame. The view never
//     changes when the layer does. A composite is one card (a chip); zoomed
//     in, its inside fades in within the card's body, in place and scaled
//     into it, recursively (`renderInsides`), and the bar names the chips
//     the view is inside (Layer 1, Layer 2, …). Step 3: a click selects a
//     card, a pin or a wire (inside a chip revealed enough too, by full
//     address, ui/lib/plane-engine-edit.js); with the bar's Edit on, a drag
//     from a pin connects, Delete removes, the menu adds a module (the
//     schematic's browser) or removes, each a `patch` at its level: the
//     top level for an instrument, the composite's for a chip's inside
//     (its definition, every instance of it); Escape steps out one chip.
// The levels are nested fades of one zoom; no rectangle moves, and zoom
// never changes the selection.
// The Stacks are `ui/plane.toml` (served as /project/plane.toml), or one
// primary Stack derived from the panel's cards (ui/lib/plane-file.js); an
// instrument is a card of the panel (the migration form) drawn at the
// Stack's width (ui/lib/plane-layout.js), its controls live as on the
// panel: each card is the panel's own code (`showWritten`) in a shadow
// root with the panel's style sheets. Every level is its own layer (the
// Stacks' HTML, the Setup's SVG, each Stack's Wiring, Control and Engine
// SVG), one transform for the view; each is laid out lazily, when it
// first shows, and cached; nothing is laid out per zoom frame. View state
// only: the plane writes no file of its own (rule 4); its edits go through
// the existing `patch` and `panel.write`.
//
// The class is written in parts: this file holds the connection, the model, the front panels, the view, the wheel, the keys and
// the selection; ui/controls/plane/ the levels, the menu, the cabling and the edits, each its methods (`withParts`).

import { onDefaultConnection } from '../signal-ui.js';
// Every control a front panel may hold is defined on the plane's page too (the open slot card among them).
import './index.js';
import { loadWhitelist, showWritten } from './panel-editor.js';
import { generatedTree, parseContent, serialize } from '../lib/panel-tree.js';
import { graphGeneration } from '../lib/opening.js';
import { defaultPanel } from '../lib/panel.js';
import { faceAttribute, rootRules, stylesheets } from '../lib/schematic-face.js';
import { GUTTER, PU, parsePlace, parsePlate } from '../lib/plate.js';
import { PLANE_FILE, cardOfEntry, entryOf, panelCards, planeOf, stacksOf, withEntries, withInstrumentIn, withoutStack, writePlane } from '../lib/plane-file.js';
import { assignInstruments, edgePins, hasPart, instrumentTitle, roleEndpoints, stackMembers } from '../lib/plane-instruments.js';
import { absentInputBoxes, deviceEntry, keepOrder, peripherals, setupCables, throughCables } from '../lib/plane-peripherals.js';
import { textSize, textSizes } from '../lib/plane-layout.js';
import { CONTROL_BAND, ENGINE_BAND, FOCUS_BAND, LIFT, MARGIN_PX, WIRING_BAND, depthOf, engineBand, fitAll, fitScale, fitWidth, instrumentAt, levelOf, panBy, planeFades, reachesFit, scrollStack, splitDepth, toPlane, toScreen, zoomAbout, zoomStep } from '../lib/plane-zoom.js';
import { WIRING_TEXT } from '../lib/plane-wiring.js';
import { norm, placedOwners, selectionKeys } from '../lib/plane-engine-edit.js';
import { selectionNet } from '../lib/plane-net.js';
import { planeSidebar } from '../lib/plane-sidebar.js';
import { PatchSession } from '../lib/schematic-edit.js';
import { includeTitle, panelIncludes } from '../lib/include.js';
import { HIT_OPACITY, ZOOM_MS, ease, tween } from '../lib/board-zoom.js';
import { WheelKinds } from '../lib/wheel.js';
import { wheelFactor, wheelPixels } from '../lib/schematic-view.js';
import { isPressable, isTextField, registerWheel, takesWheel } from './keyboard.js';
import { ButtonPan, closePageMenu } from './button-pan.js';
import { keyCommand } from '../lib/keys.js';
import { bindAddresses } from './base.js';
import { cardsOf } from '../app/lib/cards.js';
import { CSS, PANEL_CSS } from './plane/css.js';
import { CABLES_SURROUND, DEEP_SCALE, KEY_ZOOM, LAYERS, MAX_LAYER_SCALE, MIN_SCALE, THEME, clampTop, fitIcon, hide, html, opacity, othersExpanded, pageBase, plain, readZoomLock, selectedId, svg, writeZoomLock, zoomPicksLayer } from './plane/shared.js';
import { SetupPart } from './plane/setup.js';
import { WiringPart } from './plane/wiring.js';
import { ControlPart } from './plane/control.js';
import { EnginePart } from './plane/engine.js';
import { MenuPart } from './plane/menu.js';
import { CablingPart } from './plane/cabling.js';
import { EditsPart } from './plane/edits.js';

export class SignalPlane extends HTMLElement {
  constructor() {
    super();
    this.view = { k: 0.25, x: 0, y: 0 };
    this.viewport = { w: 0, h: 0 };
    this.stops = [];
    /** The panel as read: `{html, plate, text, generated}`, or null. */
    this.panel = null;
    /** `ui/plane.toml`'s text, or null (no file). */
    this.planeText = null;
    this.graph = null;
    this.setup = null;
    this.devices = null;
    /** What is drawn, computed from the above (`compute`). */
    this.model = null;
    /** Each Stack's element: name → `{element, head, host, shadow, container, cards, sizes, key}`. */
    this.stacks = new Map();
    this.focused = null;
    this.fitted = false;
    this.wheelKinds = new WheelKinds();
    this.base = pageBase();
    this.sheets = [THEME];
    this.rootCss = '';
    this.generation = 0;
    /** Whether the list of other devices is expanded: per viewer (`OTHERS_KEY`), never in the project's text (rule 4). */
    this.othersOpen = othersExpanded();
    this.textKey = '';
    /** The instrument that opens into its Control plane (view state: follows the zoom point below the control band). */
    this.opened = null;
    /** The layer chosen in the bar when the zoom does not pick it (`zoomPicksLayer`). */
    this.layer = zoomPicksLayer() ? null : 'setup';
    this.zoomLock = readZoomLock();
    /** The depth past the Stack's fit at its scale (`depthOf`: the wiring band, view state). */
    this.lift = 0;
    /** What is selected at Wiring and Control (view state, by connection or address; zoom never changes it). */
    this.selection = null;
    /** The patches written from Wiring and Control, for undo and redo (the schematic's session model). */
    this.session = new PatchSession();
    /** Folder choices asked of the app so far (each answer names its ask). */
    this.folderAsks = 0;
    this.graphKey = '';
    /** Signal.app's channel for the card menu (ui/app/lib/cards.js `connectPlaneCards`), or null (a browser). */
    this.cardChannel = null;
    /** What the app told this window (`signal-window`: `{view: 'main', held, targets}`), or null. */
    this.windowTold = null;
    /** The Edit layout over the plane (`editLayout`), or null. */
    this.editing = null;
    /** The bar's Edit at the Engine (view state; off when the layer changes). */
    this.engineEdit = false;
    /** Instances added from an instrument's Engine, kept in it until a connection or a control joins them to one (`placedOwners`; view state of this page). */
    this.placed = new Map();
  }

  connectedCallback() {
    if (!this.shadowRoot) this.build();
    this.resize = new ResizeObserver(() => this.measure());
    this.resize.observe(this);
    this.cardResize = new ResizeObserver(() => this.relayoutSoon());
    this.stopDefault = onDefaultConnection((connection) => this.attach(connection));
  }

  disconnectedCallback() {
    this.resize?.disconnect();
    this.cardResize?.disconnect();
    this.stopDefault?.();
    this.detach();
  }

  build() {
    const root = this.attachShadow({ mode: 'open' });
    this.tabIndex = 0;
    this.stage = html('div', { className: 'stage' });
    this.world = html('div', { className: 'world' });
    // The Setup's cables behind the Stacks (the owner's, 2026-11-07), its peripherals, pins and a dragged cable over them.
    this.cableSvg = svg('svg', { class: 'setup' });
    this.setupSvg = svg('svg', { class: 'setup' });
    this.world.append(this.cableSvg, this.setupSvg);
    this.bar = html('nav', { className: 'bar' });
    this.notes = html('div', { className: 'notes', role: 'status' });
    // The sidebar: a fixed column left of the stage, what is selected and its net (`renderSide`); the stage, and the view, beside it.
    this.side = html('aside', { className: 'side' });
    this.stage.append(this.world, this.bar, this.notes);
    if (this.barDock) this.dockBar(this.barDock);
    root.append(html('style', { textContent: CSS }), this.side, this.stage);
    this.renderSide();
    // The wheel: the plane's own on every layer (captured before a knob or a fader sees it when the layer is chosen alone).
    this.stage.addEventListener('wheel', (e) => this.wheelCapture(e), { passive: false, capture: true });
    this.stage.addEventListener('wheel', (e) => this.wheel(e), { passive: false });
    registerWheel(this);
    this.stage.addEventListener('pointerdown', (e) => this.pointerDownCapture(e), true);
    this.stage.addEventListener('pointerdown', (e) => this.pointerDown(e));
    // The right or the middle button dragged pans (a right click that does not move keeps its menu).
    // A right click that does not move opens its menu on the release; a double right click toggles the zoom lock.
    this.buttonPan = new ButtonPan(this, {
      capture: this.stage,
      pan: (dx, dy) => {
        this.settleTravel();
        this.setView(panBy(this.view, dx, dy));
      },
      doubleRight: () => this.toggleZoomLock(),
      closeMenu: () => closePageMenu(),
      skip: (event) => this.overEditor(event),
    });
    this.stage.addEventListener('pointerdown', (e) => this.buttonPan.down(e), true);
    this.stage.addEventListener('pointermove', (e) => this.buttonPan.move(e), true);
    this.stage.addEventListener('pointerup', (e) => this.buttonPan.up(e), true);
    this.stage.addEventListener('pointercancel', (e) => this.buttonPan.up(e), true);
    this.stage.addEventListener('lostpointercapture', (e) => this.buttonPan.lost(e));
    this.stage.addEventListener('pointermove', (e) => this.pointerMove(e));
    this.stage.addEventListener('pointerup', (e) => this.pointerUp(e));
    this.stage.addEventListener('pointercancel', () => this.cancelPointer());
    this.stage.addEventListener('lostpointercapture', (e) => {
      if (this.gesture?.id === e.pointerId) this.cancelPointer();
    });
    this.stage.addEventListener('dblclick', (e) => this.doubleClick(e));
    this.addEventListener('keydown', (e) => this.key(e), true);
  }

  // The connection.

  attach(connection) {
    this.detach();
    this.connection = connection;
    if (!connection) return;
    const on = (event, fn) => {
      const stop = connection.on(event, fn);
      if (typeof stop === 'function') this.stops.push(stop);
    };
    on('graph', (graph) => this.graphSeen(graph));
    on('welcome', () => this.fetchAll());
    // A saved Setup change, from any window or `signal mcp --attach` (`setup.apply`, a cable's `device.route` or
    // `device.unroute`): the host pushes `setup` with all the Setup level needs, so nothing is read again.
    on('setup', (push) => this.setupPushed(push));
    // ADR 0052 phase 4: the adapted devices' state (locking, drift, suspect) read every two seconds while playing
    // (`setup.devices` without `refresh`: the list the host holds, no enumeration), drawn only when it changed.
    const poll = setInterval(() => this.pollClocks(), 2000);
    this.stops.push(() => clearInterval(poll));
    on('reload', () => this.readPlane());
    on('describe', (description) => this.described(description));
    on('panel.written', (message) => {
      if ((message?.file ?? 'main.html') === 'main.html') this.readPanel();
    });
    on('app', (app) => {
      const generation = app?.generation ?? null;
      if (generation !== null && generation !== this.appGeneration) {
        const changed = this.appGeneration !== undefined;
        this.appGeneration = generation;
        if (changed) this.reset();
      }
    });
    if (connection.status === undefined || connection.status === 'open') this.fetchAll();
  }

  detach() {
    this.innerStream?.stop?.();
    this.innerStream = null;
    for (const stop of this.stops.splice(0)) stop();
    this.connection = null;
  }

  request(message) {
    return this.connection?.request?.(message) ?? Promise.reject(new Error('not connected'));
  }

  /** Another project: nothing of the last one's drawing is kept. */
  reset() {
    this.generation++;
    this.panel = null;
    this.planeText = null;
    this.graph = null;
    this.model = null;
    this.fitted = false;
    this.touched = false;
    this.focused = null;
    this.stopTravel();
    this.sheets = [THEME];
    this.rootCss = '';
    this.panelCards = [];
    this.cards = [];
    this.layout = null;
    this.panelPending = false;
    this.opened = null;
    this.lift = 0;
    this.selection = null;
    this.graphKey = '';
    this.closeChooser();
    this.closeEditLayout();
    this.updateInner([]);
    for (const s of this.stacks.values()) s.element.remove();
    this.stacks.clear();
    this.fetchAll();
  }

  fetchAll() {
    this.readPanel();
    this.readSetup();
    const gen = this.generation;
    this.request({ type: 'graph' }).then(
      (graph) => gen === this.generation && this.graphSeen(graph),
      () => {},
    );
  }

  /** The panel (`panel.read` of main.html; without one, the generated panel of `describe`). */
  readPanel() {
    const gen = this.generation;
    this.request({ type: 'panel.read', file: 'main.html' }).then(
      async (read) => {
        if (gen !== this.generation) return;
        if (read?.exists && typeof read.html === 'string') {
          this.pageSeen(read.text ?? '');
          this.panelSeen({ html: read.html, plate: read.plate ?? null, generated: false });
        } else {
          this.pageSeen('');
          this.generatedFrom(this.connection?.description ?? null);
        }
      },
      () => {},
    );
  }

  /** A generated panel follows `describe` (ADR 0047 §2: `generatedTree`, as the panel's first write writes it). */
  async generatedFrom(description) {
    if (!description) {
      this.panelPending = true;
      return;
    }
    this.panelPending = false;
    const rules = await loadWhitelist();
    const tree = generatedTree(defaultPanel(description));
    this.panelSeen({ html: serialize(tree, rules), plate: tree.plate ?? null, generated: true });
  }

  described(description) {
    if (this.panelPending || this.panel?.generated) this.generatedFrom(description);
    // ADR 0035 §10: another set of top-level includes, other instruments.
    const keys = panelIncludes(description).map((i) => `${i.key}\t${i.name ?? ''}`).join('\n');
    if (keys !== this.includeKeys) {
      this.includeKeys = keys;
      this.recompute();
    }
  }

  /** ADR 0035 §10: a card of the plane's own per top-level include (after the panel's), its instrument the include's key, its front panel the include's panel. */
  includeCards() {
    return panelIncludes(this.connection?.description ?? null).map((i) => ({ id: `include-${i.key}`, index: null, heading: includeTitle(i.key, i), place: null, slot: null, binds: [], include: i.key }));
  }

  /** `ui/plane.toml`, read again with every graph (a hand edit of it shows): the text, or null without one. */
  readPlane() {
    const gen = this.generation;
    if (typeof fetch !== 'function' || !this.base) return Promise.resolve();
    return fetch(new URL(PLANE_FILE, this.base).href, { cache: 'no-store' })
      .then((r) => (r.ok ? r.text() : null))
      .catch(() => null)
      .then((text) => {
        if (gen !== this.generation || text === this.planeText) return;
        this.planeText = text;
        this.recompute();
      });
  }

  /**
   * The Setup and the device inventory as listed: read when the project
   * opens (and after a refused cable). Never refreshed here (`setup.devices`
   * without `refresh`: the list the host holds, no enumeration of the
   * hardware, which pauses the control thread). Only the latest read is
   * drawn, and a `setup` push that came while it ran wins over it.
   */
  readSetup() {
    const gen = this.generation;
    const read = (this.setupReads = (this.setupReads ?? 0) + 1);
    const pushes = this.setupPushes;
    return Promise.all([this.request({ type: 'setup.get' }).catch(() => null), this.request({ type: 'setup.devices' }).catch(() => null)]).then(([setup, devices]) => {
      if (gen !== this.generation || read !== this.setupReads) return;
      // A push that came meanwhile holds a Setup and a list at least as new.
      if (pushes !== this.setupPushes) return;
      this.setup = setup;
      this.devices = devices;
      this.recompute();
    });
  }

  /** The adapted devices' state, read again while playing; the drawing follows when it changed (ADR 0052 phase 4). */
  pollClocks() {
    if (!this.setup?.playing || globalThis.document?.hidden || this.clockPolling) return;
    this.clockPolling = true;
    this.request({ type: 'setup.devices' })
      .then((reply) => {
        const now = JSON.stringify([reply?.secondaries ?? [], reply?.captures ?? []]);
        const before = JSON.stringify([this.devices?.secondaries ?? [], this.devices?.captures ?? []]);
        if (now === before || !reply) return;
        this.devices = { ...(this.devices ?? {}), secondaries: reply.secondaries ?? [], captures: reply.captures ?? [] };
        this.recompute();
      })
      .catch(() => {})
      .finally(() => {
        this.clockPolling = false;
      });
  }

  /** Make this the clock device (ADR 0052 phase 4, answered question 4): the Setup's output, which restarts the run on it. */
  makeClock(key) {
    const output = deviceEntry(this.devices, key, 'output');
    if (!output) return this.say('Not changed: that device has no output here');
    this.request({ type: 'setup.apply', output })
      .then(() => this.say(`${output.name} is the clock device; the run plays again on it`))
      .catch((error) => this.say(error?.message ?? String(error)));
  }

  /** The output device box at plane point `p` that could be the clock device (present, not the clock now), or null. */
  clockCandidateAt(p) {
    for (const b of this.model?.boxes ?? []) {
      const r = this.layout?.boxes?.get(b.key);
      if (!r || p.x < r.x || p.x > r.x + r.w || p.y < r.y || p.y > r.y + r.h) continue;
      if (!b.present || !b.inputs.length || b.key === this.model.main?.key) return null;
      return b;
    }
    return null;
  }

  /** The host's `setup` push after a saved Setup change: the Setup, the run, and the device list held with where the Setup's devices are in it. */
  setupPushed(push) {
    this.setupPushes = (this.setupPushes ?? 0) + 1;
    // A device went away or came back while playing: what changed, said (the list in the push draws it).
    if (push?.notices?.length) this.say(push.notices.join(' · '));
    this.setup = push;
    this.devices = push?.devices ?? this.devices;
    this.recompute();
  }

  graphSeen(graph) {
    this.graph = graph;
    // What the Wiring and Control layouts depend on: the structure, never a value.
    this.graphKey = JSON.stringify([graph?.top?.instances?.map((i) => [i.name, i.module, i.ports?.length, i.parameters?.length]), graph?.top?.connections?.map((c) => [c.from, c.to]), Object.entries(graph?.composites ?? {}).map(([k, c]) => [k, c.connections?.map((x) => [x.from, x.to]), c.parameters?.map((x) => [x.name, x.to]), c.instances?.map((x) => [x.name, x.module, x.composite])])]);
    const cleared = this.session.graphSeen(graph);
    if (cleared?.cleared) this.say(cleared.cleared);
    // The instances kept where they were added, and an Engine selection, are this opening's (another project's names are not).
    const project = `${graph?.projectId ?? `${graph?.folder ?? ''}\n${graph?.project ?? ''}`}\n${graphGeneration(graph) ?? ''}`;
    if (project !== this.placedFor) {
      this.placed.clear();
      // Another opening orders its device boxes afresh.
      this.boxOrder = [];
      this.placedFor = project;
      if (this.selection?.kind === 'engine') this.select(null);
    }
    // The selection's net and the sidebar of the new structure (a value alone changes neither: its key).
    if (this.graphKey !== this.sideKey) {
      this.sideKey = this.graphKey;
      this.markSelection();
    }
    this.readPlane().then(() => this.recompute());
  }

  /** The panel page's style sheets, which style the front panels too, and their page-wide rules. */
  pageSeen(text) {
    const sheets = [THEME, ...stylesheets(text, this.base).filter((s) => s !== THEME)];
    if (sheets.join('\n') === this.sheets.join('\n')) return;
    this.sheets = sheets;
    const own = sheets.filter((s) => s !== THEME);
    if (typeof fetch !== 'function' || !own.length) {
      this.rootCss = '';
      return;
    }
    const gen = this.generation;
    Promise.all(own.map((href) => fetch(href, { cache: 'no-store' }).then((r) => (r.ok ? r.text() : ''), () => ''))).then((texts) => {
      if (gen !== this.generation) return;
      this.rootCss = texts.map(rootRules).filter(Boolean).join('\n');
      for (const s of this.stacks.values()) if (s.roots) s.roots.textContent = this.rootCss;
    });
  }

  async panelSeen(panel) {
    const key = `${panel.plate}\n${panel.html}`;
    if (this.panel && `${this.panel.plate}\n${this.panel.html}` === key) return;
    const gen = this.generation;
    this.rules ??= await loadWhitelist();
    if (gen !== this.generation) return;
    this.panel = panel;
    const parsed = parseContent(panel.html, this.rules, { mode: 'read' });
    /** The panel's cards in its order (`panelCards`); `this.cards` are they with their instrument entries (`withEntries`, once the slots are known). */
    this.panelCards = parsed.tree ? panelCards(parsed.tree) : [];
    this.cards = withEntries(this.panelCards, this.slotsWithParts());
    for (const s of this.stacks.values()) s.key = null;
    this.recompute();
  }

  // The model: what is drawn, from the files.

  recompute() {
    if (!this.panel || !this.rules) return;
    const instances = this.graph?.top?.instances ?? [];
    const connections = this.graph?.top?.connections ?? [];
    const slots = this.slotsWithParts();
    const plateWidth = parsePlate(this.panel.plate)?.w ?? null;
    // The one identity rule (ui/lib/plane-file.js): a card showing a slot with a part is that slot's instrument; an include's card, the include's.
    const includes = this.includeCards();
    const cards = withEntries([...(this.panelCards ?? []), ...includes], slots);
    this.cards = cards;
    const keys = includes.map((c) => c.include);
    const assigned = assignInstruments({ instances, connections, cards, includes: keys });
    // An instance added from an instrument's Engine stays in it until it is joined to one (view state, `placedOwners`).
    const { owner, forget, seen } = placedOwners(assigned, this.placed, instances, new Set([...cards.map((c) => entryOf(c)), ...slots]));
    for (const name of forget) this.placed.delete(name);
    for (const name of seen) this.placed.get(name).seen = true;
    // The unstacked warning needs the plane: computed on the plane read (or derived), then checked with it.
    let shown = planeOf(this.planeText, cards, plateWidth, { slots: [...slots, ...keys] });
    const members = stackMembers(shown.plane, owner, instances);
    if (!shown.derived) shown = planeOf(this.planeText, cards, plateWidth, { slots: [...slots, ...keys], unstacked: members.unstacked });
    const { stackOf, unstacked } = stackMembers(shown.plane, owner, instances);
    const pins = new Map(shown.plane.stacks.map((s) => [s.name, edgePins(s, owner, stackOf, connections)]));
    const endpoints = roleEndpoints(instances);
    // The host's routing (ADR 0038 §5.8) is of the project as it was read: an edit of the outputs (a version, a layout) reads it again, once per change.
    const outputs = endpoints.map((e) => `${e.name} ${e.role} ${e.layout}`).join('\n');
    // Before both the Setup and the graph are in, there is nothing to compare: the first graph is not an edit.
    const known = Boolean(this.setup && this.graph);
    if (known && this.routedOutputs !== undefined && outputs !== this.routedOutputs) this.readSetup();
    this.routedOutputs = known ? outputs : undefined;
    const { boxes: listed, bindings, main } = peripherals({ setup: this.setup, devices: this.devices, endpoints });
    const cables = setupCables(pins, bindings);
    // A device's input wired straight to a device's output (ADR 0038 §7): no Stack pin between them.
    const through = throughCables({ instances, connections, setup: this.setup, devices: this.devices, bindings });
    // An input device unplugged: its box hollow, "not present".
    // A whole box for every device (the owner's, 2026-11-01), in the system's order, never by use (the owner's,
    // 2026-11-07: a rewired cable moved the outputs); an unplugged device's box stays where it was (`keepOrder`).
    const kept = keepOrder([...listed, ...absentInputBoxes(through, listed)], this.boxOrder);
    this.boxOrder = kept.order;
    const boxes = kept.boxes;
    const others = [];
    this.model = { plane: shown.plane, derived: shown.derived, problems: shown.problems, cards, owner, stackOf, pins, endpoints, boxes, others, bindings, cables, through, unstacked, main };
    if (!this.focused || !shown.plane.stacks.some((s) => s.name === this.focused)) this.focused = shown.plane.stacks[0]?.name ?? null;
    const focusedStack = shown.plane.stacks.find((s) => s.name === this.focused);
    if (!focusedStack?.instruments.includes(this.opened)) this.opened = focusedStack?.instruments[0] ?? null;
    this.renderStacks();
    this.relayout();
    this.showNotes();
  }

  /** The top-level slots with a part (ADR 0046), whose cards are their instruments. */
  slotsWithParts() {
    return (this.graph?.top?.instances ?? []).filter(hasPart).map((i) => i.name);
  }

  showNotes() {
    const problems = this.model?.problems ?? [];
    this.notes.replaceChildren(...problems.map((p) => html('p', { className: p.severity, textContent: p.message })), ...(this.said ? [this.said] : []));
  }

  // The Stacks' front panels.

  /** Each Stack's element, its front panels rendered once per panel text and Stack (never per frame). */
  renderStacks() {
    const names = new Set(this.model.plane.stacks.map((s) => s.name));
    for (const [name, s] of this.stacks) {
      if (names.has(name)) continue;
      s.element.remove();
      this.stacks.delete(name);
    }
    for (const stack of this.model.plane.stacks) {
      let s = this.stacks.get(stack.name);
      if (!s) {
        s = this.createStack(stack.name);
        this.stacks.set(stack.name, s);
      }
      const key = `${this.panel.plate}\n${this.panel.html}\n${stack.width}\n${stack.instruments.join(' ')}`;
      if (s.key === key) continue;
      s.key = key;
      s.title.textContent = stack.name;
      s.count.textContent = `${stack.instruments.length} instrument${stack.instruments.length === 1 ? '' : 's'}`;
      this.renderPanels(s, stack);
    }
  }

  createStack(name) {
    const element = html('div', { className: 'stack' });
    element.dataset.stack = name;
    const head = html('div', { className: 'stack-head', title: 'Focus this Stack (Enter)' });
    const title = html('b');
    const count = html('span', { className: 'count' });
    head.append(html('span', { textContent: 'Stack' }), title, count, fitIcon(`Put Stack ${name} on the screen`, () => this.fitOnScreen(name, null)));
    head.addEventListener('click', () => this.focusStack(name));
    const rack = html('div', { className: 'rack' });
    const host = html('div', { className: 'panels' });
    const shadow = host.attachShadow({ mode: 'open' });
    const links = html('div', { hidden: true });
    const roots = html('style', { textContent: this.rootCss });
    const note = html('p', { className: 'face-note' });
    shadow.append(links, html('style', { textContent: PANEL_CSS }), roots, note);
    // ADR 0051 phase 2: the Wiring level behind the panels, the Control plane under them, the cable being drawn over all;
    // the Engine layer (2026-11-03) with them, in the same coordinates.
    const wiringSvg = svg('svg', { class: 'wiring' });
    const controlSvg = svg('svg', { class: 'control' });
    const engineSvg = svg('svg', { class: 'engine' });
    const rubberSvg = svg('svg', { class: 'drag' });
    wiringSvg.style.display = 'none';
    controlSvg.style.display = 'none';
    engineSvg.style.display = 'none';
    element.append(rack, wiringSvg, controlSvg, engineSvg, host, rubberSvg, head);
    this.world.insertBefore(element, this.setupSvg);
    return { element, head, title, count, rack, host, shadow, links, roots, note, wiringSvg, controlSvg, engineSvg, rubberSvg, container: null, cards: new Map(), sizes: new Map(), key: null };
  }

  /** The style sheets of the panel, linked in a Stack's shadow root. */
  linkSheets(s) {
    const have = [...s.shadow.querySelectorAll('link')].map((l) => l.href);
    if (have.join('\n') === this.sheets.join('\n')) return;
    for (const link of s.shadow.querySelectorAll('link')) link.remove();
    s.links.after(...this.sheets.map((href) => Object.assign(document.createElement('link'), { rel: 'stylesheet', href })));
  }

  /** A Stack's instruments: the panel rendered by its own code, only this Stack's cards kept, in its order. */
  async renderPanels(s, stack) {
    this.linkSheets(s);
    for (const card of s.cards.values()) this.cardResize.unobserve(card);
    const container = html('div', { className: 'face-panel' });
    s.container?.remove();
    s.container = container;
    s.shadow.append(container);
    s.cards = new Map();
    s.sizes = new Map();
    const key = s.key;
    const error = await this.showPanel(container, this.panel.html);
    if (s.key !== key) return;
    s.note.textContent = error ? `ui/main.html: ${error}` : '';
    const grid = container.querySelector(':scope > .signal-cards');
    const elements = [...(grid?.children ?? [])];
    const byId = new Map();
    (this.cards ?? []).forEach((card, i) => {
      // ADR 0035 §10: an include's front panel is its own panel, rooted at it.
      if (card.include) byId.set(entryOf(card), { element: Object.assign(document.createElement('signal-include'), { id: `include-${card.include}` }), card });
      else if (elements[card.index ?? i]) byId.set(entryOf(card), { element: elements[card.index ?? i], card });
    });
    // The cards as the app names them across windows (ADR 0032, `cardsOf`: in the whole panel's order, so before the Stack keeps its own).
    s.named = new Map(cardsOf(container).map((c) => [c.raw, c]));
    for (const element of elements) element.remove();
    for (const entry of stack.instruments) {
      const found = byId.get(entry);
      if (!found) continue;
      grid.append(found.element);
      if (found.card.include) found.element.setAttribute('bind', `/${found.card.include}`);
      s.cards.set(entry, found.element);
      this.cardResize.observe(found.element);
    }
    this.applyHeld(s);
    this.measureCards(s, stack);
    this.relayout();
  }

  /** The panel's text drawn into `container` by the panel's own code (`showWritten`); its error, or null. */
  showPanel(container, text) {
    return showWritten(container, text, (name, value) => faceAttribute(name, value, '', this.base));
  }

  /** Each card's natural size at its width (a placed card: its place's; else the Stack's), measured once per text and when it changes. */
  measureCards(s, stack) {
    const width = stack.width * PU;
    let changed = false;
    for (const [entry, element] of s.cards) {
      const card = cardOfEntry(entry, this.cards ?? []);
      const place = parsePlace(card?.place ?? null);
      const w = place ? place.w * PU - 2 * GUTTER : width;
      element.style.width = `${w}px`;
      if (place) element.style.height = `${place.h * PU - 2 * GUTTER}px`;
      const h = place ? place.h * PU - 2 * GUTTER : element.offsetHeight;
      // Not shown (a hidden tab): measured again when it is.
      if (!(h > 0)) continue;
      const size = { entry, w, h: Math.ceil(h / PU) * PU, x: place ? place.x * PU + GUTTER : null };
      const old = s.sizes.get(entry);
      if (old?.w !== size.w || old?.h !== size.h || old?.x !== size.x) {
        s.sizes.set(entry, size);
        changed = true;
      }
    }
    return changed;
  }

  relayoutSoon() {
    if (this.relayoutPending) return;
    this.relayoutPending = true;
    requestAnimationFrame(() => {
      this.relayoutPending = false;
      let changed = false;
      for (const stack of this.model?.plane.stacks ?? []) {
        const s = this.stacks.get(stack.name);
        if (s && this.measureCards(s, stack)) changed = true;
        // A part's cards are drawn after the panel: one another window holds gets its placeholder then.
        if (s && this.heldCards().size) this.applyHeld(s);
      }
      if (changed) this.relayout();
    });
  }

  // The view.

  measure() {
    const r = this.stage?.getBoundingClientRect?.();
    if (!r) return;
    const w = Math.round(r.width);
    const h = Math.round(r.height);
    if (w === this.viewport.w && h === this.viewport.h) return;
    const was = this.viewport;
    this.viewport = { w, h };
    if (!(w > 0)) return;
    // Shown again (a tab): the panels are measured now.
    if (!was.w) this.relayoutSoon();
    if (!this.layout) return;
    if (!this.fitted || !this.touched) {
      this.fitted = true;
      this.view = fitAll(this.layout.bounds, this.viewport);
    } else if (Math.abs(this.scaleRatio() - 1) < 1e-6 || this.level() === 'stack') {
      const rect = this.focusRect();
      if (rect) this.view = fitWidth(rect, this.viewport, this.view);
    }
    this.render();
  }

  /** At the Setup level the focus follows the pointer: the Stack under screen point `at`, else the nearest. */
  focusUnder(at) {
    if (!this.layout?.stacks.size) return;
    const p = toPlane(this.view, at);
    let best = null;
    for (const [name, r] of this.layout.stacks) {
      const dx = Math.max(r.x - p.x, 0, p.x - (r.x + r.w));
      const dy = Math.max(r.y - p.y, 0, p.y - (r.y + r.h));
      const d = Math.hypot(dx, dy);
      if (!best || d < best.d) best = { name, d };
    }
    if (best && best.name !== this.focused) {
      this.focused = best.name;
      this.barKey = null;
    }
  }

  /** The focused Stack's rectangle (plane units), or null. */
  focusRect() {
    return (this.focused && this.layout?.stacks.get(this.focused)) || null;
  }

  /** The focused Stack's instrument rectangles on the plane (plane units), for the instrument that opens. */
  instrumentRects() {
    const rect = this.focusRect();
    const s = this.stacks.get(this.focused);
    if (!rect || !s?.layout) return [];
    return s.layout.rects.map((r) => ({ entry: r.entry, x: rect.x + r.x, y: rect.y + r.y, w: r.w, h: r.h }));
  }

  /** The focused Stack's fit scale (the zoom's reference), or the whole plane's. */
  fitK() {
    const rect = this.focusRect();
    return rect && this.viewport.w ? fitScale(rect, this.viewport) : null;
  }

  /** The view's depth (`depthOf`): its scale over the focused Stack's fit, plus the lift at the fit. Every level and fade is a function of it. */
  ratio(view = this.view, lift = this.lift) {
    const fit = this.fitK();
    return fit ? depthOf(view.k / fit, lift) : 0;
  }

  /** The view's scale over the focused Stack's fit alone. */
  scaleRatio(view = this.view) {
    const fit = this.fitK();
    return fit ? view.k / fit : 0;
  }

  /** The opened instrument's engine band (`engineBand`, from its cube as laid out; the default until it is). */
  engineBandNow() {
    // Below the control band the default band does: no Control plane is laid out before it first shows.
    // A chosen layer draws each drawing wholly in or out: no cube decides a band there.
    if (this.layer || this.ratio() < CONTROL_BAND[0]) return ENGINE_BAND;
    const cube = this.controlNow()?.layout?.cube;
    const fit = this.fitK();
    if (!cube || !fit || !this.viewport.w) return ENGINE_BAND;
    const cubeFit = Math.min((this.viewport.w - 2 * MARGIN_PX) / cube.w, (this.viewport.h - 2 * MARGIN_PX) / cube.h);
    return engineBand(depthOf(cubeFit / fit, LIFT));
  }

  level(view = this.view) {
    if (this.layer) return this.layer;
    return levelOf(this.ratio(view), this.engineBandNow());
  }

  /** The depth the fades are drawn at: the zoom's, or the chosen layer's own (each drawing wholly in or out). */
  fadeDepth() {
    if (!this.layer) return this.ratio();
    if (this.layer === 'setup') return 0;
    if (this.layer === 'stack') return 1;
    if (this.layer === 'wiring') return WIRING_BAND[1];
    if (this.layer === 'control') return CONTROL_BAND[1];
    return this.engineBandNow()[1];
  }

  /**
   * The opacities drawn now (`planeFades` at `fadeDepth`). At the Engine
   * layer chosen alone only the Engine drawing shows in the focused Stack:
   * the front panels, the Wiring and the Control drawings are out.
   */
  fadesNow() {
    const fades = planeFades(this.fadeDepth(), this.engineBandNow());
    return this.layer === 'engine' ? { ...fades, panels: 0, controls: 0, board: 0, openWiring: 0, sheet: 0, deep: 1 } : fades;
  }

  /** The person (or a command) moved the view: from now on it is theirs, never fitted again by itself. */
  setView(view) {
    this.stopTravel();
    this.touched = true;
    this.view = view;
    this.render();
  }

  /**
   * Dev-only, for measuring (ADR 0051 test 9: at most 5 000 drawn elements; docs/benchmarks.md):
   * what the plane holds and draws now. `elements`: every element under it, the front panels'
   * and controls' shadow roots included; `drawn`: those shown (not `display: none`, `[hidden]` or
   * `visibility: hidden`, under no zero opacity); both per layer (`setup`, each Stack by name,
   * `chrome` the bar and notes; the Engine drawing is its Stack's). `renders` and `renderMs`: the
   * view's renders since the plane was made, and their script time. Reads computed styles,
   * so it is called by a measurement, never per frame. Never writes anything. An order of
   * magnitude, not an exact count: light-DOM children of a shadow host count whether slotted
   * or not, and overlays on the stage (the chooser, Edit layout) are in no layer.
   */
  metrics() {
    const walk = (node, shown, out) => {
      for (const child of node.children ?? []) {
        let on = shown;
        if (on) {
          const style = getComputedStyle(child);
          on = style.display !== 'none' && !child.hidden && Number(style.opacity) > 0;
          if (on && style.visibility === 'hidden') {
            out.elements++;
            if (child.shadowRoot) walk(child.shadowRoot, on, out);
            walk(child, on, out);
            continue;
          }
        }
        out.elements++;
        if (on) out.drawn++;
        if (child.shadowRoot) walk(child.shadowRoot, on, out);
        walk(child, on, out);
      }
      return out;
    };
    const layer = (element) => {
      if (!element) return { elements: 0, drawn: 0 };
      const style = getComputedStyle(element);
      const on = style.display !== 'none' && !element.hidden && Number(style.opacity) > 0 && style.visibility !== 'hidden';
      return walk(element, on, { elements: 1, drawn: on ? 1 : 0 });
    };
    const setup = [layer(this.cableSvg), layer(this.setupSvg)];
    const layers = { setup: { elements: setup[0].elements + setup[1].elements, drawn: setup[0].drawn + setup[1].drawn }, chrome: { elements: 0, drawn: 0 } };
    for (const part of [this.bar, this.notes]) {
      const counted = layer(part);
      layers.chrome.elements += counted.elements;
      layers.chrome.drawn += counted.drawn;
    }
    const stacks = {};
    for (const [name, s] of this.stacks) stacks[name] = layer(s.element);
    const all = [layers.setup, layers.chrome, ...Object.values(stacks)];
    return {
      level: this.level(),
      view: { ...this.view },
      focused: this.focused,
      opened: this.opened,
      elements: all.reduce((n, c) => n + c.elements, 0),
      drawn: all.reduce((n, c) => n + c.drawn, 0),
      layers: { ...layers, stacks },
      renders: this.renders ?? 0,
      renderMs: Math.round((this.renderMs ?? 0) * 1000) / 1000,
    };
  }

  /** The view drawn: one transform, the fades of its ratio; each level's drawing laid out once, when it first shows. */
  render() {
    const t0 = performance.now();
    this.drawView();
    this.renders = (this.renders ?? 0) + 1;
    this.renderMs = (this.renderMs ?? 0) + performance.now() - t0;
  }

  /** The zoom came to rest: canvases draw again at the scale now seen. */
  settleLater() {
    // No compositor layer, not even while zooming (the owner's, 2026-11-02): every frame is drawn at the scale it is
    // seen at, vectors and text sharp. Canvases (the piano roll) draw again once the zoom rests (`signal-rescale`).
    clearTimeout(this.settleTimer);
    this.settleTimer = setTimeout(() => {
      if (typeof Event === 'function') document.dispatchEvent?.(new Event('signal-rescale'));
    }, 150);
  }

  drawView() {
    if (!this.world || !this.viewport.w) return;
    const v = this.view;
    const transform = `translate(${v.x}px, ${v.y}px) scale(${v.k})`;
    if (this.world.style.transform !== transform) {
      this.world.style.transform = transform;
      // A layer only while the scale changes: a pan alone moves the drawing as drawn, sharp.
      if (v.k !== this.drawnK) this.settleLater();
      this.drawnK = v.k;
    }
    this.renderText(v.k);
    const r = this.fadeDepth();
    const fades = this.fadesNow();
    const level = this.layer ?? levelOf(r, this.engineBandNow());
    this.dataset.level = level;
    // The cables fade less than the rest of the Setup: deeper in, they still show through the Wiring level's Stack.
    opacity(this.cableSvg, Math.max(fades.setup, CABLES_SURROUND));
    opacity(this.setupSvg, fades.setup);
    for (const [name, s] of this.stacks) {
      const focused = name === this.focused;
      opacity(s.element, focused ? 1 : fades.setup);
      // The focused Stack's front panels, card by card: the opened instrument's live controls come back at Control (x-ray).
      for (const [entry, card] of s.cards) {
        // At Control every instrument's live controls show over its sheet; deeper, the opened one's.
        const opened = focused && (entry === this.opened || fades.sheet > 0);
        const o = !focused ? 1 : opened ? fades.controls : fades.panels;
        opacity(card, o);
        const hidden = o < 0.002 ? 'hidden' : '';
        if (card.style.visibility !== hidden) {
          card.style.visibility = hidden;
          card.toggleAttribute('data-faded', Boolean(hidden));
        }
        // Faded to the surround (the Engine under it), it takes no press: a click goes to the wire under it.
        const inert = o < HIT_OPACITY;
        if (card.inert !== inert) {
          card.inert = inert;
          card.style.pointerEvents = inert ? 'none' : '';
        }
        const xray = opened && fades.control > 0;
        if (card.hasAttribute('data-xray') !== xray) card.toggleAttribute('data-xray', xray);
      }
      if (!focused) {
        hide(s.wiringSvg);
        hide(s.controlSvg);
        hide(s.engineSvg);
      }
    }
    this.renderWiring(fades);
    this.renderControl(fades);
    this.renderEngine(fades);
    this.renderBar(level, this.layer ? this.scaleRatio() : r, level === 'engine' ? this.chipsNow() : []);
  }

  /** The Setup level's text sizes at scale `k` (`textSizes`: readable at the Setup's fit, never past the room the layout gives them), as custom properties every level's text reads. */
  renderText(k) {
    const sizes = textSizes(k);
    const key = Object.values(sizes).map((n) => n.toFixed(2)).join(' ');
    if (key === this.textKey) return;
    this.textKey = key;
    for (const [name, size] of Object.entries(sizes)) this.world.style.setProperty(`--t-${name}`, `${size.toFixed(2)}px`);
    // The Wiring level's text under the same rule: never below its least size on screen.
    for (const [name, rule] of Object.entries(WIRING_TEXT)) this.world.style.setProperty(`--w-${name}`, `${textSize(rule, k).toFixed(2)}px`);
  }

  // Travel: a focus, Fit, Escape and Enter animate the view (ADR 0047 §8's curve), at once with reduced motion.

  travel(to, lift = this.lift) {
    this.stopTravel();
    this.touched = true;
    const from = this.view;
    const fromLift = this.lift;
    const reduced = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    if (reduced) {
      this.view = to;
      this.lift = lift;
      this.render();
      return;
    }
    const start = performance.now();
    this.travelTarget = to;
    this.travelLift = lift;
    const step = (now) => {
      const t = Math.min(1, (now - start) / ZOOM_MS);
      this.lift = t >= 1 ? lift : fromLift + (lift - fromLift) * ease(t);
      this.view = t >= 1 ? to : plain(tween(from, to, ease(t)));
      this.render();
      this.traveling = t < 1 ? requestAnimationFrame(step) : null;
    };
    this.traveling = requestAnimationFrame(step);
  }

  stopTravel() {
    if (this.traveling) cancelAnimationFrame(this.traveling);
    this.traveling = null;
  }

  /** A travel under way ends where it was going (a scroll during a focus scrolls the fitted Stack, never one half-way there). */
  settleTravel() {
    if (!this.traveling) return;
    this.stopTravel();
    this.view = this.travelTarget;
    this.lift = this.travelLift ?? this.lift;
  }

  /** Setup → Stack (ADR 0051 §8): the Stack's width fills the stage, its top in view. */
  focusStack(name) {
    if (!this.layout?.stacks.has(name)) return;
    this.focused = name;
    this.barKey = null;
    const rect = this.layout.stacks.get(name);
    const keep = this.level() !== 'setup' ? this.view : null;
    if (this.layer === 'setup') this.layer = 'stack';
    this.travel(fitWidth(rect, this.viewport, keep), 0);
  }

  /**
   * A new, empty Stack standing at `at` (plane px), written to ui/plane.toml
   * in one patch (\`panel.restore\` of the file, so the plane's Undo takes it
   * back). Without a file the derived Stack is written first, as it stands.
   */
  addStack(at) {
    const plane = this.model?.plane;
    if (!plane) return;
    const names = new Set(plane.stacks.map((s) => s.name));
    let n = plane.stacks.length + 1;
    while (names.has(`stack_${n}`)) n++;
    const name = `stack_${n}`;
    const width = plane.stacks[0]?.width ?? 160;
    const stacks = stacksOf(plane);
    stacks.push({ name, at: [Math.round(at.x / PU), Math.round(at.y / PU)], width, instruments: [] });
    this.writeStacks({ schema_version: plane.schema_version ?? 1, stacks }, `Stack ${name} created`);
  }

  /** ui/plane.toml written as `plane` in one patch (`panel.restore` of the file: one undo), then said (`what`). */
  writeStacks(plane, what) {
    const op = { op: 'panel.restore', file: PLANE_FILE, text: writePlane(plane) };
    if (this.planeText !== null && this.planeText !== undefined) op.was = this.planeText;
    return this.writePatch([op], what).then((written) => written && this.say(`${what} (ui/plane.toml)`));
  }

  /** An empty Stack taken off the plane; one with instruments stays until they are moved to another. */
  removeStack(name) {
    const plane = withoutStack(this.model?.plane, name);
    if (!plane) return this.say(`Not removed: move the instruments of ${name} to another Stack first`);
    if (this.focused === name) {
      this.focused = plane.stacks[0].name;
      this.barKey = null;
    }
    return this.writeStacks(plane, `Stack ${name} removed`);
  }

  /** Instrument `entry` moved to the end of Stack `to`; its cables stay. */
  moveToStack(entry, to) {
    const plane = withInstrumentIn(this.model?.plane, entry, to);
    return plane ? this.writeStacks(plane, `${instrumentTitle(entry, this.cards)} moved to ${to}`) : this.say('Not moved: it is already there');
  }

  /** The zoom lock on or off (its button, a double right click). */
  toggleZoomLock() {
    this.zoomLock = !this.zoomLock;
    writeZoomLock(this.zoomLock);
    this.zoomLockButton?.setAttribute('aria-pressed', String(this.zoomLock));
    this.say(this.zoomLock ? 'Zoom lock on: the wheel scrolls' : 'Zoom lock off: the wheel zooms');
  }

  /**
   * A screen icon's click (the owner's, 2026-11-02): the Stack, or one of its
   * instruments, glides onto the screen whole (the view's travel; the layer
   * is kept). The Stack becomes the focused one; an instrument the opened one.
   */
  fitOnScreen(name, entry) {
    const rect = this.layout?.stacks.get(name);
    if (!rect) return;
    if (this.focused !== name) {
      this.focused = name;
      this.barKey = null;
    }
    let target = rect;
    if (entry) {
      const r = this.stacks.get(name)?.layout?.rects.find((x) => x.entry === entry);
      if (!r) return;
      target = { x: rect.x + r.x, y: rect.y + r.y, w: r.w, h: r.h };
      this.opened = entry;
      this.barKey = null;
    }
    this.touched = true;
    this.travel(fitAll(target, this.viewport), 0);
  }

  /** The whole plane in view: the Setup level. */
  fitSetup() {
    if (this.layer && this.layer !== 'setup') this.chooseLayer('setup');
    if (this.layout) this.travel(fitAll(this.layout.bounds, this.viewport), 0);
  }

  /** The view zoomed about `at` (the stage's centre) to depth `z` (`depthOf`); the selection is untouched. */
  travelTo(z, at = { x: this.viewport.w / 2, y: this.viewport.h / 2 }) {
    const fit = this.fitK();
    if (!fit) return;
    const { r, lift } = splitDepth(z);
    let to = zoomAbout(this.view, (fit * r) / this.view.k, at, fit, this.engineBandNow()[1]);
    to = { ...to, ...clampTop(to, this.focusRect(), this.viewport) };
    this.travel(to, lift);
  }

  /** Wiring → Control: the instrument at the stage's centre opens, the view zoomed about its centre to the control band's end. */
  openAtCentre() {
    const centre = { x: this.viewport.w / 2, y: this.viewport.h / 2 };
    const entry = instrumentAt(this.instrumentRects(), toPlane(this.view, centre));
    if (entry) this.opened = entry;
    this.barKey = null;
    this.travelTo(CONTROL_BAND[1], centre);
  }

  /** Control → Engine (the coupled zoom): the view zoomed on into the engine band, about the opened instrument's centre. */
  enterEngine() {
    const r = this.instrumentRects().find((x) => x.entry === this.opened);
    if (!r) return;
    this.travelTo(this.engineBandNow()[1], toScreen(this.view, { x: r.x + r.w / 2, y: r.y + r.h / 2 }));
  }

  // The pointer, the wheel, the keys.

  point(event) {
    const r = this.stage.getBoundingClientRect();
    return { x: event.clientX - r.left, y: event.clientY - r.top };
  }

  /** On a front panel's control (a signal-* element of a panel's shadow root): the control's, not the plane's. */
  onControl(event) {
    for (const node of event.composedPath?.() ?? []) {
      if (node === this.stage) return false;
      if (node?.classList?.contains?.('face-panel')) return false;
      if (typeof node?.localName === 'string' && node.localName.startsWith('signal-') && node.localName !== 'signal-plane') return true;
    }
    return false;
  }

  /** The selection (view state, by connection or address): zoom never changes it; each level marks its own drawing of it. */
  select(selection) {
    this.selection = selection;
    this.markSelection();
    this.markNear();
  }

  /** The sidebar drawn for the selection (ui/lib/plane-sidebar.js): hidden while nothing is selected. */
  renderSide() {
    if (!this.side) return;
    const model = planeSidebar(this.selection, { graph: this.graph, net: this.selNet });
    const close = html('button', { className: 'side-close', type: 'button', title: 'Close (Escape)', textContent: '×' });
    close.addEventListener('click', () => this.select(null));
    const head = html('header');
    head.append(html('h2', { textContent: model.title }));
    if (this.selection) head.append(close);
    const parts = [head];
    if (model.subtitle) parts.push(html('p', { className: 'side-sub', textContent: model.subtitle }));
    if (model.rows.length) {
      const dl = html('dl');
      for (const r of model.rows) dl.append(html('dt', { textContent: r.label }), html('dd', { textContent: r.value }));
      parts.push(dl);
    }
    for (const section of model.sections) {
      const box = html('section');
      box.append(html('h3', { textContent: `${section.title} · ${section.items.length + section.more}` }));
      for (const item of section.items) {
        const link = html('button', { className: 'side-link', type: 'button', textContent: item.label, title: `Select ${item.address}` });
        link.addEventListener('click', () => {
          this.select({ kind: 'address', address: item.address });
          this.showAddress(item.address);
        });
        box.append(link);
      }
      if (section.more) box.append(html('p', { className: 'side-sub', textContent: `and ${section.more} more` }));
      parts.push(box);
    }
    if (model.copy.length) {
      const copy = html('button', { className: 'side-action', type: 'button', textContent: model.copy.length === 1 ? 'Copy address' : `Copy ${model.copy.length} addresses` });
      copy.addEventListener('click', () => {
        navigator.clipboard?.writeText(model.copy.join('\n')).then(() => this.say('Copied'), () => this.say('The clipboard took nothing'));
      });
      parts.push(copy);
    }
    this.side.replaceChildren(...parts);
  }

  markSelection() {
    // The Engine's elements by key (an inside built later marks itself as it is drawn, `keyed`).
    // The selection's whole net (ui/lib/plane-net.js): every level and layer marks its part of it.
    this.selNet = selectionNet(this.graph, this.selection);
    this.selKeys = selectionKeys(this.selection, this.selNet);
    this.renderSide();
    for (const s of this.stacks.values()) {
      for (const layer of [s.wiringSvg, s.controlSvg, s.engineSvg]) {
        if (this.selNet) layer?.setAttribute('data-net', '');
        else layer?.removeAttribute('data-net');
      }
      for (const list of [s.engineKeyed, ...[...(s.insidesBuilt ?? [])].map((chip) => chip.keyed)]) {
        for (const element of list ?? []) element.classList?.toggle('selected', (element.planeKeys ?? [element.getAttribute('data-key')]).some((key) => this.selKeys.has(key)));
      }
    }
    for (const s of this.stacks.values()) {
      for (const elements of [s.wiringElements, s.controlElements]) {
        if (!elements) continue;
        for (const [id, element] of elements) element.classList?.toggle('selected', selectedId(this.selection, id, s, this.selNet));
      }
      // The packages' pins at every layer: a pin of the net marked; one only the net marks is let go otherwise.
      for (const list of Object.values(s.netMarks ?? {})) {
        for (const element of list) {
          const on = Boolean(this.selNet?.addresses.has(norm(element.netAddress)));
          if (on) element.classList?.add('selected');
          else if (element.netOnly) element.classList?.remove('selected');
        }
      }
    }
  }

  /** A pointer cancelled or its capture lost: no cable is left half drawn, no pan left running. */
  cancelPointer() {
    this.gesture = null;
    this.drag = null;
    this.clearRubber();
    this.pinTag(null);
    this.markNear();
    if (this.cableDrag) {
      this.cableDrag.target?.rect?.classList.remove('target');
      this.ghost?.setAttribute('d', '');
      this.cableDrag = null;
    }
  }

  say(text) {
    clearTimeout(this.sayTimer);
    this.said?.remove();
    this.said = null;
    if (!text) return;
    this.said = html('p', { className: 'said', textContent: text });
    this.notes.append(this.said);
    this.sayTimer = setTimeout(() => {
      this.said?.remove();
      this.said = null;
    }, 6000);
  }

  doubleClick(event) {
    if (this.overEditor(event)) return;
    if (this.onControl(event)) return;
    const name = this.stackAt(event);
    if (name && this.level() === 'setup') this.focusStack(name);
  }

  /** The layer chosen alone: the wheel is the plane's everywhere on it, over a knob or a fader too (the owner's, 2026-11-02). */
  wheelCapture(event) {
    if (!this.layer || this.overEditor(event)) return;
    event.stopPropagation();
    event.preventDefault();
    this.wheelZoom(event, false);
  }

  /**
   * The wheel: at the Setup level a mouse's wheel and a pinch zoom about the
   * pointer, a trackpad's two-finger scroll pans; at the Stack level and
   * below the wheel scrolls the Stack and a pinch (or Ctrl+wheel) zooms.
   * Zooming in until the Stack fills the stage snaps to its fit (focus).
   */
  wheel(event) {
    if (this.overEditor(event)) return;
    if (!takesWheel(this, event)) return;
    event.preventDefault();
    this.wheelZoom(event, false);
  }

  /** The wheel gesture's kind (`WheelKinds`), classified once per event. */
  kindOf(event) {
    if (event.signalPlaneKind === undefined) event.signalPlaneKind = this.wheelKinds.kind(event, event.timeStamp);
    return event.signalPlaneKind;
  }

  wheelZoom(event, forced) {
    const kind = event.ctrlKey ? 'pinch' : this.kindOf(event);
    const level = this.level();
    const rect = this.focusRect();
    const mode = event.deltaMode ?? 0;
    if (this.layer && !forced) {
      // The layer chosen alone: the wheel does the same on every layer (the owner's, 2026-11-02). A mouse's wheel and a
      // pinch zoom about the pointer; a trackpad's two fingers pan; Shift with a mouse's wheel pans up and down.
      if (kind === 'trackpad') return this.setView(panBy(this.view, -wheelPixels(event.deltaX || 0, mode), -wheelPixels(event.deltaY || 0, mode)));
      if (kind === 'mouse' && (event.shiftKey || this.zoomLock)) return this.setView(panBy(this.view, 0, -wheelPixels(event.deltaY || event.deltaX || 0, mode)));
      // Locked, a pinch (or Ctrl with the wheel) zooms nothing either.
      if (this.zoomLock) return;
    } else if (level !== 'setup' && rect && kind !== 'pinch' && !forced) {
      // The Stack and below: the wheel scrolls (a trackpad's sideways travel pans, when zoomed past the width).
      const dy = wheelPixels(event.deltaY || 0, mode);
      const dx = kind === 'trackpad' ? wheelPixels(event.deltaX || 0, mode) : 0;
      this.settleTravel();
      this.setView(scrollStack(panBy(this.view, this.scaleRatio() > 1.0001 ? -dx : 0, 0), dy, rect, this.viewport));
      return;
    }
    if (kind === 'trackpad' && !forced) {
      const dx = wheelPixels(event.deltaX || 0, mode);
      const dy = wheelPixels(event.deltaY || 0, mode);
      this.setView(panBy(this.view, -dx, -dy));
      return;
    }
    const d = event.deltaY || (event.shiftKey ? event.deltaX : 0);
    if (!d) return;
    this.zoomBy(wheelFactor(d, { deltaMode: mode, pinch: kind === 'pinch' }), this.point(event));
  }

  /** A zoom by `factor` about screen point `at`: coming to a Stack's fit from below focuses it (its width fitted); below the control band the instrument under `at` is the one that opens. Never the selection. */
  zoomBy(factor, at) {
    if (this.layer) {
      // The layer is chosen alone: the zoom only scales, about `at` (no focus, no instrument opens, no fit stop).
      const fit = this.fitK() ?? fitScale(this.layout?.bounds ?? { w: 1, h: 1 }, this.viewport);
      // Only the Engine goes deep (into the chips); the other layers keep the earlier limit.
      const k = Math.min(fit * (this.layer === 'engine' ? DEEP_SCALE : MAX_LAYER_SCALE), Math.max(fit * MIN_SCALE, this.view.k * factor));
      this.lift = 0;
      this.setView(zoomAbout(this.view, k / this.view.k, at));
      return;
    }
    // The focus follows the pointer only before the focus band: inside it the other Stacks are fading, and another focus would jump their opacity and the ratio.
    if (this.ratio() < FOCUS_BAND[0]) this.focusUnder(at);
    const fit = this.fitK();
    const r0 = this.scaleRatio();
    // Past the engine band the zoom goes on, into the chips (still the Engine level), as far as DEEP_SCALE.
    const step = zoomStep({ view: this.view, opened: this.opened, lift: this.lift }, factor, at, { fit, rects: this.instrumentRects(), maxR: Math.max(this.engineBandNow()[1], DEEP_SCALE + LIFT) });
    if (step.opened !== this.opened) {
      this.opened = step.opened;
      this.barKey = null;
    }
    let next = step.view;
    if (fit && reachesFit(r0, next.k / fit)) {
      this.lift = 0;
      // The zoom stops at the fit about the pointer (no jump in scale), and the Stack glides to fill the width.
      const rect = this.focusRect();
      const stop = zoomAbout(this.view, fit / this.view.k, at, fit);
      this.view = stop;
      this.touched = true;
      this.travel(fitWidth(rect, this.viewport, stop));
      return;
    } else if (fit && next.k / fit >= 1) {
      // Zoomed past the fit: the Stack stays in view vertically.
      next = { ...next, ...clampTop(next, this.focusRect(), this.viewport) };
    }
    this.lift = step.lift ?? this.lift;
    this.setView(next);
  }

  /**
   * The keys, commands of the shared keymap (scope `plane`, ui/lib/keys.default.js;
   * rebindable in keys.toml): `plane.in` goes in a level, `plane.out` out;
   * `plane.whole` shows the whole plane; `plane.zoom_in` and `plane.zoom_out`
   * zoom about the centre; the line and page commands scroll the focused
   * Stack; at Wiring and Control `plane.delete` removes the selected cable
   * and `plane.undo`, `plane.redo` undo and redo the patches written there,
   * at the Engine with Edit on the same for its connections and instances;
   * inside a chip `plane.out` steps out one chip level.
   * Captured before the plane's parts see them, but nothing else is taken:
   * Space reaches the page's keys (ui/controls/keyboard.js), where it plays
   * and stops the transport (ADR 0039); a field being typed in keeps every
   * key, a button or link its Space and Enter.
   */
  key(event) {
    if (event.defaultPrevented) return;
    // Edit layout over the plane: its Escape closes it; the plane underneath takes no key.
    if (this.editing) {
      if (event.key === 'Escape') {
        event.preventDefault();
        this.closeEditLayout();
      }
      return;
    }
    const path = event.composedPath?.() ?? [];
    // The Add module browser keeps its keys (it closes on its own Escape).
    if (this.addBrowser?.holds(event)) return;
    const target = path[0] ?? event.target;
    if (isTextField(target)) return;
    if (event.key === 'Escape' && this.chooser) {
      event.preventDefault();
      this.closeChooser();
      return;
    }
    // The list of other devices' head is a button of the drawing.
    if ((event.key === 'Enter' || event.key === ' ') && path.some((n) => n?.dataset?.othersToggle !== undefined)) {
      event.preventDefault();
      this.toggleOthers();
      return;
    }
    if (isPressable(target) && (event.key === 'Enter' || event.key === ' ')) return;
    const command = keyCommand('plane', event)?.id ?? null;
    if (!command) return;
    const level = this.level();
    if (command === 'plane.undo' || command === 'plane.redo') {
      // At the Setup and the Stack too (a Stack created or moved there); at the Engine with Edit on.
      if (level !== 'engine' || this.engineEditing()) {
        event.preventDefault();
        this.writePatch([], '', command === 'plane.redo' ? +1 : -1);
      }
      return;
    }
    if (command === 'plane.out' && this.selection && (level === 'wiring' || level === 'control' || level === 'engine')) {
      // A selection is let go first.
      event.preventDefault();
      this.select(null);
      return;
    }
    if (command === 'plane.out' && level === 'engine' && this.outOneChip()) {
      event.preventDefault();
      event.stopPropagation?.();
      return;
    }
    if (this.layer && (command === 'plane.out' || command === 'plane.in')) {
      const ids = LAYERS.map(([id]) => id);
      const next = ids[ids.indexOf(level) + (command === 'plane.in' ? 1 : -1)];
      event.preventDefault();
      event.stopPropagation?.();
      if (next && (next === 'setup' || this.focused)) this.chooseLayer(next);
      return;
    }
    if (command === 'plane.out') {
      event.preventDefault();
      if (level === 'engine') this.travelTo(CONTROL_BAND[1]);
      else if (level === 'control') this.travelTo(WIRING_BAND[1]);
      else if (level === 'wiring') this.focusStack(this.focused);
      else if (level === 'stack') this.fitSetup();
      return;
    }
    if (this.onControl(event)) return;
    if (command === 'plane.delete') {
      // At the Engine only its own selection, with Edit on (a Wiring cable marked there is removed at Wiring).
      const mine = level === 'wiring' || level === 'control' || (level === 'engine' && this.selection?.kind === 'engine');
      if (mine && this.deleteSelection()) event.preventDefault();
      return;
    }
    const centre = { x: this.viewport.w / 2, y: this.viewport.h / 2 };
    const rect = this.focusRect();
    const page = this.viewport.h * 0.875;
    const scroll = { 'plane.line_down': 80, 'plane.line_up': -80, 'plane.page_down': page, 'plane.page_up': -page }[command];
    if (command === 'plane.in') {
      event.preventDefault();
      if (level === 'setup' && this.focused) this.focusStack(this.focused);
      else if (level === 'stack') this.travelTo(WIRING_BAND[1]);
      else if (level === 'wiring') this.openAtCentre();
      else if (level === 'control') this.enterEngine();
    } else if (command === 'plane.whole') {
      event.preventDefault();
      this.fitSetup();
    } else if (command === 'plane.zoom_in' || command === 'plane.zoom_out') {
      event.preventDefault();
      this.zoomBy(command === 'plane.zoom_in' ? KEY_ZOOM : 1 / KEY_ZOOM, centre);
    } else if (scroll !== undefined && rect && level !== 'setup') {
      event.preventDefault();
      this.setView(scrollStack(this.view, scroll, rect, this.viewport));
    }
  }

  // Show in (the app's context menu): a bound address revealed on its front panel.

  /** The addresses the front panels bind or read. */
  shownAddresses() {
    const out = [];
    for (const s of this.stacks.values()) for (const card of s.cards.values()) for (const e of card.querySelectorAll('[bind]')) out.push(...bindAddresses(e));
    return out;
  }

  /** Focuses the Stack holding a control bound to one of `addresses` and scrolls it into view; returns the controls found. */
  reveal(addresses, whole = false) {
    // Shown just now (another tab): measured first, so the view is not computed for an empty stage.
    this.measure();
    const wanted = new Set(addresses);
    for (const [name, s] of this.stacks) {
      const controls = [...s.cards.values()].flatMap((card) => [...card.querySelectorAll('[bind]')]).filter((e) => bindAddresses(e).some((a) => wanted.has(a)));
      if (!controls.length) continue;
      const element = whole ? (controls[0].closest('.signal-card') ?? controls[0]) : controls[0];
      const rect = this.layout?.stacks.get(name);
      if (rect) {
        this.focused = name;
        this.barKey = null;
        const fitted = fitWidth(rect, this.viewport);
        const top = element.getBoundingClientRect();
        const host = s.host.getBoundingClientRect();
        // The control's y on the plane: its offset in the Stack's panels at the panels' own scale.
        const scale = host.width > 0 ? s.host.offsetWidth / host.width || 1 / this.view.k : 1 / this.view.k;
        const y = rect.y + (top.top - host.top) * scale;
        const view = scrollStack(fitted, y * fitted.k + fitted.y - this.viewport.h / 3, rect, this.viewport);
        this.travel(view, 0);
      }
      return whole ? controls.map((c) => c.closest('.signal-card') ?? c) : controls;
    }
    return [];
  }
}

/**
 * The methods and accessors of `parts` made the class's own: one element, its levels in files of their own (ui/controls/plane/).
 * A name in two of them is an error, never an override.
 */
function withParts(target, parts) {
  for (const part of parts) {
    for (const [name, member] of Object.entries(Object.getOwnPropertyDescriptors(part.prototype))) {
      if (name === 'constructor') continue;
      if (Object.hasOwn(target.prototype, name)) throw new Error(`<signal-plane>: ${name} is defined twice (${part.name})`);
      Object.defineProperty(target.prototype, name, member);
    }
  }
}

withParts(SignalPlane, [SetupPart, WiringPart, ControlPart, EnginePart, MenuPart, CablingPart, EditsPart]);

customElements.get('signal-plane') ?? customElements.define('signal-plane', SignalPlane);
