// <signal-schematic>: the project's signal path as an infinite-zoom SVG
// schematic with clickable parts (M2.9-1, ADR 0026 §2–3,
// docs/ui-controls.md "Schematic"). It draws the `graph` message: the top
// level's instances and connections, laid out (ui/lib/schematic-layout.js)
// with the positions stored in ui/schematic.toml; zooming in on a composite
// chip fades its inside (its die) in, drawn in its package, and zooming out
// fades it out along the same curve (2026-10-31, semantic zoom); a click or a
// double-click travels into it, and Escape or a breadcrumb back out
// (ADR 0047 §8, phase 3; ui/lib/board-zoom.js,
// ui/lib/schematic-scene.js, ui/lib/schematic-open.js). One view
// transform, wheel and pinch zoom about the pointer, the background drags to
// pan, keys + − 0 and the arrows. Clicking selects an instance, a port or a
// wire and shows it in the sidebar; dragging a box moves it, its wires
// following (`schematic.move`).
// M2.9-3: the bar's Edit patch switch edits the patch
// (ui/controls/schematic-editor.js); off, nothing of it takes an input.
// The selected instance's signal inputs, outputs and parameters on screen carry a meter, scaled to each port's range, from scope and parameters streams
// (ui/lib/schematic-levels.js). Nothing is drawn or streamed while hidden or
// switched off, and nothing runs between events: no animation loop.
// M2.9-1b: each drawn level is one group, kept with its elements; a pan or a
// zoom changes only the groups' matrices, and elements are built again, by
// key, only when what is visible changes (ui/lib/schematic-draw.js). A
// project that stops loading (`graph.error`) leaves the last drawing on
// screen, marked stale, under its diagnostics.
// 2026-10-17 (the owner's "a selection is not visible", "every node and
// every cable should have its own context menu"): the selection is marked
// unmistakably without moving anything (a selected wire drawn again, thick,
// over a halo, above its level's other wires), a wire under the pointer is
// drawn thicker, and an instance, a wire, a pin and the background have a
// context menu (ui/lib/schematic-menu.js): Signal.app's, which shows these
// items first, or in a browser this element's own.
// 2026-10-17 (the owner's "a properties window appears in the top right
// corner which sometimes covers things. Better would be a fixed sidebar on
// the left", "it should be possible to select … grouped groups too"): the
// card is a fixed sidebar left of the drawing area (ui/lib/schematic-sidebar.js),
// collapsible, and several parts can be selected at once
// (ui/lib/schematic-select.js): Shift- or ⌘-click, a Shift-drag on the
// background, ⌘A; a group's boxes drag together and Delete removes them all.
// ADR 0030 §1 (the owner's "we can not trace neither visually, nor in the
// side panel where the signal goes and comes from"): Trace signal (the
// context menu, T on the selection) follows a pin's, a wire's or a box's
// connections across composite boundaries (ui/lib/schematic-trace.js); the
// trace is highlighted at every level drawn and the rest dimmed, boundary
// pins' labels say what lies behind them, and the sidebar's Trace section
// lists it by level, each node a link that reveals it. It survives
// entering and leaving composites and a `graph` push; Escape ends it; it
// goes to the next module or through modules (M2.13-2).
// M2.13-2 (ADR 0030 §1, §3; the owner's "on the outside of the composite
// you can't see which of the 20 inputs is what"): composites' and frames'
// pins are labelled (at first at a fixed size; see 2026-10-20 below), grouped where they would collide
// (ui/lib/schematic-labels.js), a frame's pins with where they connect
// outside and a box's, hovered or traced, where they go inside; a pair's
// wires are one bundle at small scale, fanning out as the view zooms in
// (ui/lib/schematic-bundle.js).
// 2026-10-20 (the owner's "everything should zoom nicely", "on the outside
// and on the inside of the composite, the connecting interface should be
// named", "tracing must be able to go through the composite"): every text
// is drawn in its level's units and scales with the view (labels, summaries,
// counts in each level's group; detail by size, too small hidden); an open
// composite's box pins are joined to its frame pins and named outside its
// edge; a boundary pin's sidebar lists its other side, Go inside / outside.
// 2026-10-22 (the owner's "when I zoom in, a composite opens automatically.
// It would be better if it opened on a click, and there were an × in the
// top-right corner to close it"): a click on a closed composite's box opens
// it where it is, the box's point under the pointer kept in its frame; the
// frame's × (and Escape) closes it and what is open inside it, the view
// kept still; zooming and panning open and close nothing.
//
// The class is written in parts: this file holds the connection, the graph, the layouts, the view and the keys;
// ui/controls/schematic/ the drawing, the levels of depth, the pointer, the menu, the sidebar, the trace, the labels and the meters, each its methods (`withParts`).

import { onDefaultConnection } from '../signal-ui.js';
import { SchematicEditor } from './schematic-editor.js';
import { ContextMenu } from './context-menu.js';
import { resolver } from '../lib/schematic-trace.js';
import { projectKey } from '../lib/schematic-palette.js';
import { reselectAll, traceTarget } from '../lib/schematic-select.js';
import { insideKey, layout } from '../lib/schematic-layout.js';
import { dieSignature, relayout, structureKey } from '../lib/board-memo.js';
import { levelData } from '../lib/slot.js';
import { breadcrumbs, rebase } from '../lib/schematic-scene.js';
import { reselect } from '../lib/schematic-hit.js';
import { staleNotice } from '../lib/schematic-inspector.js';
import { commandView, deckWheelView, fit, IDENTITY, pan, wheelView, zoomAt } from '../lib/schematic-view.js';
import { ButtonPan, closePageMenu } from './button-pan.js';
import { WheelKinds } from '../lib/wheel.js';
import { keyCommand, keymap, shownKeys, wheelCommand } from '../lib/keys.js';
import { registerWheel, takesWheel } from './keyboard.js';
import { exportFacts } from '../lib/schematic-groups.js';
import { panelControls } from '../lib/schematic-controls.js';
import { ControlProperties } from './schematic-control-node.js';
import { levelControls, levelFaces } from '../lib/parts.js';
import { SchematicFaces } from './schematic-faces.js';
import { SchematicBoard } from './schematic-board.js';
import { el, html, MARGIN_PX } from './schematic/shared.js';
import { CSS } from './schematic/css.js';
import { DrawPart } from './schematic/draw.js';
import { MarksPart } from './schematic/marks.js';
import { DepthPart } from './schematic/depth.js';
import { PointerPart } from './schematic/pointer.js';
import { MenuPart } from './schematic/menu.js';
import { SidePart } from './schematic/side.js';
import { TracePart } from './schematic/trace.js';
import { LabelsPart } from './schematic/labels.js';
import { LevelsPart } from './schematic/levels.js';
import { withParts } from '../lib/with-parts.js';

export class SignalSchematic extends HTMLElement {
  constructor() {
    super();
    this.view = IDENTITY;
    this.viewport = { w: 0, h: 0 };
    this.graph = null;
    /** What each module type is (`moduleInfo` of the last `modules` reply), and of which project; a request in flight. */
    this.modulesKnown = { info: null, project: null, asking: null };
    this.layouts = new Map();
    /** Positions moved here and not yet in a pushed `graph`: level → instance → {x, y}. */
    this.moved = new Map();
    this.open = new Set();
    this.pinned = new Set();
    /** ADR 0047 §8: the view's travel into a chip or out of one (`{from, to, start, done}`), or null. */
    this.zooming = null;
    /** The person zoomed out since the last frame: a die gone below its threshold is left (`leaveFaded`). */
    this.zoomedOut = false;
    /** The person zoomed in since the last frame, about this screen point: a die come over its threshold opens (`openRisen`). */
    this.zoomedIn = null;
    this.drawn = null;
    /** Each drawn level's group and its elements, by path. */
    this.groups = new Map();
    /** The paths of the groups in the SVG, in order. */
    this.order = [];
    this.crumbKey = null;
    /** The elements marked `selected` (a Set) and `hover`. */
    this.marked = { selected: new Set(), hover: null };
    /** The wire under the pointer (a hit), and the target of an open context menu. */
    this.hovered = null;
    this.menuState = null;
    /** The keyboard's menu anchor while its right click is dispatched. */
    this.keyMenu = null;
    /** Each selected wire's copy and halo, in its level's overlay; each selected pin's ring (by the element marked). */
    this.halos = new Map();
    this.rings = new Map();
    /** The host's last word on its scope slots (`scopes`, else `describe`). */
    this.scopes = null;
    this.scopesPushed = false;
    this.fitted = false;
    /** The selection: hits, each part once, the last the one added last (ui/lib/schematic-select.js). */
    this.selected = [];
    this.gesture = null;
    /** The wheel gesture's kind (a mouse, a trackpad, a pinch), kept for the gesture. */
    this.wheelKinds = new WheelKinds();
    this.pending = false;
    this.barsPending = false;
    this.stops = [];
    this.levelSubs = new Map();
    /** Each metered plan port's last span, `{lo, hi, text}`. */
    this.levels = new Map();
    /** Each metered scope port's range (null: the dBFS scale). */
    this.levelRanges = new Map();
    /** The parameters stream of the selected instance's parameters: `{key, stop, addresses}`, or null. */
    this.paramStream = null;
    /** The instances the fault guard muted in the run (`app.mutedInstances`), as a set of addresses. */
    this.mutedSet = new Set();
    this.mutedKey = '';
    this.refused = new Map();
    this.bars = new Map();
    /** A node's element → its level bars, `[[address, {bar, fill, width}]]`. */
    this.barsOf = new WeakMap();
    this.levelTimer = null;
    this.retryTimer = null;
    this.cardValues = new Map();
    this.cardStop = null;
    this.cardRows = [];
    /** The sidebar's live level of a selected pin: `{address, fill, state}`, or null. */
    this.sideMeter = null;
    /** The trace (ADR 0030 §1): `{start, direction, result, badges, version}`, or null. */
    this.tracing = null;
    this.traceVersion = 0;
    /** A boundary pin's one-hop note, by side and address, for the `graph` shown. */
    this.notes = new Map();
    /** The closed composite under the pointer (its address), whose pins show where they go inside. */
    this.hoveredBox = null;
    /** The panel's controls (ui/lib/schematic-controls.js): the panel text read last, its controls, drawn as nodes of the top level. */
    this.panelText = null;
    this.panelControls = [];
    /** Each drawn control's value text, by its node's id: `{text, node}`, written in place. */
    this.controlTexts = new Map();
    /** The sidebar's editor of a selected control's attributes (ui/controls/schematic-control-node.js). */
    this.controlProperties = new ControlProperties(this);
    /** The slots' faces (2026-10-30, ui/controls/schematic-faces.js): their parts drawn as on the panel, over their boxes. */
    this.faces = new SchematicFaces(this);
    /** The pin under the pointer (a hit), which lights the face controls bound to it. */
    this.hoveredPort = null;
    /** ADR 0047 §5–7: the device view, the plate over the board (ui/controls/schematic-board.js). */
    this.board = new SchematicBoard(this);
  }

  /** The part selected last (the context menu's and the keyboard's), or null. */
  get selection() {
    return this.selected.at(-1) ?? null;
  }

  /**
   * The instance whose ports carry meters (2026-10-25: only the selected
   * one): the selected instance, or the instance of a selected pin.
   */
  get metered() {
    const s = this.selection;
    if (s?.kind === 'instance') return s.address;
    if (s?.kind === 'port' && s.node?.kind === 'instance') return `${s.path}/${s.node.name}`;
    return null;
  }

  /** `app.mutedInstances`: the boxes marked muted change only when the list does. */
  mutedSeen(app) {
    const list = Array.isArray(app?.mutedInstances) ? app.mutedInstances : [];
    const key = list.join('\t');
    if (key === this.mutedKey) return;
    this.mutedKey = key;
    this.mutedSet = new Set(list);
  }

  connectedCallback() {
    if (!this.shadowRoot) this.build();
    this.resize = new ResizeObserver(() => this.measure());
    this.resize.observe(this);
    this.resize.observe(this.stage);
    this.onVisibility = () => this.activity();
    document.addEventListener('visibilitychange', this.onVisibility);
    this.stopDefault = onDefaultConnection((connection) => this.attach(connection));
    this.menuCloser = (event) => {
      if (this.menu.isOpen && !event.composedPath().includes(this.menu.list)) this.menu.close();
    };
    this.menuBlur = () => this.menu.close();
    window.addEventListener('pointerdown', this.menuCloser, true);
    window.addEventListener('blur', this.menuBlur);
  }

  disconnectedCallback() {
    this.resize?.disconnect();
    document.removeEventListener('visibilitychange', this.onVisibility);
    this.stopDefault?.();
    window.removeEventListener('pointerdown', this.menuCloser, true);
    window.removeEventListener('blur', this.menuBlur);
    this.menu.close();
    this.detach();
  }

  build() {
    const root = this.attachShadow({ mode: 'open' });
    this.tabIndex = 0;
    const style = html('style', { textContent: CSS });
    this.stage = html('div', { className: 'stage' });
    this.svg = el('svg', { role: 'img', 'aria-label': 'Signal schematic' });
    this.bar = html('div', { className: 'bar' });
    this.crumbs = html('nav', { className: 'crumbs' });
    const fitButton = html('button', { type: 'button', textContent: 'Fit', title: 'Fit (0)' });
    fitButton.addEventListener('click', () => this.fitTop());
    const reset = html('button', { type: 'button', textContent: 'Reset layout', title: 'Forget the moved positions of the level shown' });
    reset.addEventListener('click', () => this.resetLayout(this.currentLevel()));
    const resetAll = html('button', { type: 'button', textContent: 'Reset all', title: 'Forget every moved position (removes ui/schematic.toml)' });
    resetAll.addEventListener('click', () => this.resetLayout(null));
    this.bar.append(this.crumbs, fitButton, reset, resetAll);
    this.board.build(this.bar, fitButton);
    this.message = html('div', { className: 'message' });
    this.staleBox = html('section', { className: 'diagnostics' });
    this.tip = html('div', { className: 'tip' });
    this.marquee = html('div', { className: 'marquee' });
    // ADR 0037, editable insides: a slot's inside shown says whose it is, or that an edit makes it the slot's own.
    this.insideNote = html('div', { className: 'inside-note', role: 'status' });
    this.stage.append(this.svg, this.faces.layer, this.message, this.staleBox, this.tip, this.marquee, this.insideNote);
    const main = html('div', { className: 'main' });
    main.append(this.bar, this.stage);
    root.append(style, this.buildSide(), main);
    this.editor = new SchematicEditor(this);
    this.editor.build(this.bar, this.stage);
    this.svg.addEventListener('pointerdown', (e) => this.pointerDown(e));
    this.svg.addEventListener('pointermove', (e) => this.pointerMove(e));
    this.svg.addEventListener('pointerup', (e) => this.pointerUp(e));
    this.svg.addEventListener('pointercancel', () => this.cancelGesture());
    // Capture lost mid-gesture (not the release, which ends it first): let go, as cancelled.
    this.svg.addEventListener('lostpointercapture', (e) => {
      if (this.gesture && e.pointerId === this.gesture.pointer) this.cancelGesture();
    });
    this.svg.addEventListener('pointerleave', () => {
      this.hoveredPort = null;
      this.hideTip();
      this.hoverWire(null);
      this.hoverBox(null);
    });
    this.svg.addEventListener('dblclick', (e) => this.doubleClick(e));
    this.svg.addEventListener('wheel', (e) => this.wheel(e), { passive: false });
    // On the Deck (`plane`, ADR 0051's amendment of 2026-11-02) the wheel is the board's over all of its stage, a face's
    // knob or fader too, and the right or the middle button held pans; the standalone schematic keeps its own.
    this.stage.addEventListener('wheel', (e) => this.deckWheel(e), { passive: false, capture: true });
    this.buttonPan = new ButtonPan(this, {
      capture: this.stage,
      pan: (dx, dy) => {
        this.stopZoom();
        this.setView(pan(this.view, dx, dy));
      },
      doubleRight: () => this.dispatchEvent(new CustomEvent('signal-zoom-lock', { bubbles: true, composed: true })),
      closeMenu: () => {
        closePageMenu(this.ownerDocument);
        this.closeMenu();
      },
      skip: (event) => !this.onDeck() || this.editor.holds(event),
    });
    this.stage.addEventListener('pointerdown', (e) => {
      if (this.buttonPan.down(e)) this.closeMenu();
    }, true);
    this.stage.addEventListener('pointermove', (e) => this.buttonPan.move(e), true);
    this.stage.addEventListener('pointerup', (e) => this.buttonPan.up(e), true);
    this.stage.addEventListener('pointercancel', (e) => this.buttonPan.up(e), true);
    this.stage.addEventListener('lostpointercapture', (e) => this.buttonPan.lost(e));
    // The Add module browser's panes scroll with the wheel: they are not the drawing's.
    registerWheel(this, (event) => event.composedPath().includes(this.stage) && !this.editor.holds(event));
    // Safari's pinch.
    // On the Deck over the whole stage (a face's control too, as the wheel), else over the drawing.
    this.svg.addEventListener('gesturestart', (e) => this.onDeck() || this.pinch(e, true));
    this.svg.addEventListener('gesturechange', (e) => this.onDeck() || this.pinch(e, false));
    this.stage.addEventListener('gesturestart', (e) => this.onDeck() && this.pinch(e, true), true);
    this.stage.addEventListener('gesturechange', (e) => this.onDeck() && this.pinch(e, false), true);
    this.addEventListener('keydown', (e) => this.key(e));
    // Its own context menu, where no page menu took the right click (in a browser).
    this.menu = new ContextMenu({ label: 'Schematic' });
    root.append(this.menu.list);
    this.addEventListener('contextmenu', (e) => this.ownMenu(e));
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
    on('graph', (graph) => this.setGraph(graph));
    on('graph.error', (error) => this.stale(error));
    on('scopes', (scopes) => this.scopesSeen(scopes, true));
    on('welcome', () => {
      this.faces?.reconnected();
      this.fetch();
    });
    on('describe', () => this.described());
    on('panel.written', (message) => {
      if ((message?.file ?? 'main.html') === 'main.html' && typeof message.html === 'string') this.panelSeen(message.html);
      // A slot's part written (Edit layout, Group into slot): its faces show it at once; the main panel, the plate (ADR 0047 §5).
      this.faces?.written(message);
    });
    on('unsaved', () => this.refreshCard());
    on('app', (app) => {
      this.mutedSeen(app);
      this.activity();
    });
    if (connection.status === undefined || connection.status === 'open') this.fetch();
  }

  detach() {
    for (const stop of this.stops.splice(0)) stop();
    this.releaseLevels();
    this.stopCardStream();
    this.connection = null;
  }

  fetch() {
    this.connection?.request?.({ type: 'graph' }).then(
      (graph) => this.setGraph(graph),
      (error) => {
        if (error.code === 'does-not-load') this.stale(error.reply ?? error);
        else this.say(error.code === 'closed' ? '' : `No schematic: ${error.message}`);
      },
    );
  }

  /** `graph.error`: the last drawing stays, marked stale, under the diagnostics. */
  stale(error) {
    // Another project's error: its drawing is not this one's, so it goes.
    if (this.graph && 'folder' in error && error.folder !== this.graph.folder) {
      this.resetProject();
      this.graph = null;
      this.svg.replaceChildren();
      this.crumbs.replaceChildren();
      this.showSide();
    }
    const notice = staleNotice(error, Boolean(this.graph));
    const title = html('h3', { textContent: notice.title });
    this.staleBox.replaceChildren(title, document.createTextNode(notice.text));
    this.staleBox.style.visibility = 'visible';
    this.svg.classList.toggle('stale', Boolean(this.graph));
  }

  setGraph(graph) {
    this.staleBox.style.visibility = 'hidden';
    this.svg.classList.remove('stale');
    // Another project (its `projectId`, never its name: two projects may share one): nothing of the last one's view is kept.
    if (this.graph && projectKey(graph) !== projectKey(this.graph)) this.resetProject();
    const old = new Map(this.layouts);
    // The panel's controls follow the project's panel file (read with every graph: a hand edit of it shows).
    this.readPanel();
    this.graph = graph;
    this.notes = new Map();
    this.noteResolver = resolver(graph);
    this.editor.graphSeen(graph);
    this.layouts.clear();
    this.dieOrders?.clear();
    // A move the graph holds, or written, goes; one still being written (a
    // group's later message) stays, so no box jumps back meanwhile.
    for (const [level, names] of this.moved) {
      const stored = graph.layout?.positions?.[level] ?? {};
      for (const [name, at] of names) if (!at.pending || (stored[name]?.x === at.x && stored[name]?.y === at.y)) names.delete(name);
      if (!names.size) this.moved.delete(level);
    }
    // What did not move stays where it is on screen.
    if (old.size) this.view = rebase(this.view, (level) => old.get(level) ?? null, (level) => this.layoutOf(level));
    this.say(graph.layout?.error ? `Positions ignored: ${graph.layout.error}` : '');
    // The selection is found again in the new graph; what went is let go.
    this.selected = reselectAll(this.selected, (level) => this.layoutOf(level));
    // So is the trace, computed again on the new structure.
    if (this.tracing) this.retrace();
    // So is an open menu's target; a menu whose target went closes.
    const target = this.menuState?.target;
    if (target && target.hit.kind !== 'background') {
      const again = reselect(target.hit, (level) => this.layoutOf(level));
      if (again) target.hit = again;
      else this.closeMenu();
    }
    this.showSide();
    this.schedule();
  }

  /**
   * Another project shown (review 2026-10-31: keyed by `graph.projectId`,
   * `projectKey`): its own view, fitted again, nothing open, selected,
   * traced or being moved; no layout, board memo, face or plate geometry of
   * the last project kept; and a reply the last project's requests get
   * late (a panel read, a part read, a move written) is ignored
   * (`projectGen`).
   */
  resetProject() {
    this.projectGen = (this.projectGen ?? 0) + 1;
    this.stopZoom();
    this.moved.clear();
    this.open = new Set();
    this.pinned = new Set();
    this.fitted = false;
    this.selected = [];
    this.view = IDENTITY;
    this.tracing = null;
    this.closeMenu();
    this.hovered = null;
    this.hoveredBox = null;
    this.hoveredPort = null;
    this.layouts.clear();
    this.lastLaid?.clear();
    this.dieOrders?.clear();
    this.crumbKey = null;
    this.panelText = null;
    this.panelControls = [];
    this.faces?.clear();
    this.board?.resetPlate();
  }

  /**
   * The project's panel file read again (`panel.read` of `main.html`): its
   * controls drawn as nodes of the top level. A project without one (the
   * generated panel) has none; a refused read leaves what is drawn; a read
   * of a project no longer shown is ignored.
   */
  readPanel() {
    const request = this.connection?.request?.({ type: 'panel.read', file: 'main.html' });
    const gen = this.projectGen ?? 0;
    request?.then(
      (read) => {
        if (gen !== (this.projectGen ?? 0)) return;
        // Its style sheets style the slots' faces as they style the panel.
        this.faces?.pageSeen(read?.exists ? (read.text ?? '') : '');
        this.panelSeen(read?.exists ? (read.html ?? read.text ?? '') : '');
      },
      () => {},
    );
  }

  /** Panel text `text` (a file's `<signal-panel>` content): its controls, the top level laid out again when they changed. */
  panelSeen(text) {
    if (text === this.panelText) return;
    this.panelText = text;
    this.panelControls = panelControls(text);
    // No panel file: no plate, nothing of one measured before.
    if (!text) this.board?.resetPlate();
    // ADR 0047 §5: the vias are these controls on the plate drawn.
    this.board?.remeasure();
    if (!this.graph) return;
    this.layouts.delete('');
    this.selected = reselectAll(this.selected, (level) => this.layoutOf(level));
    this.showSide();
    this.schedule();
  }

  /**
   * The host's free scope slots: a `scopes` push (`pushed`), or `describe`
   * until the first push. Kept with when it came and the slots held then.
   */
  scopesSeen(scopes, pushed) {
    if (!pushed && this.scopesPushed) return;
    if (typeof scopes?.free !== 'number') return;
    this.scopesPushed ||= pushed;
    this.scopes = { free: scopes.free, sinceFreedMs: scopes.sinceFreedMs ?? null, at: performance.now(), held: this.levelSubs.size };
    if (pushed) this.updateLevels();
  }

  described() {
    this.scopesSeen(this.connection?.description?.scopes, false);
    this.activity();
    // The sidebar is built again only when its rows change (a `describe`
    // that arrives after the selection, or another structure); values in place.
    const model = this.sideModel();
    const rows = (m) => (m?.parameters ?? []).map((r) => `${r.address} ${r.editable}`).join('\n');
    if (rows(model) !== rows(this.cardModel)) this.showSide();
    else this.refreshCard();
  }

  say(text) {
    this.message.textContent = text;
  }

  // What is shown.

  /** Streams flow only while shown, switched on and playing. */
  get active() {
    const c = this.connection;
    return Boolean(this.viewport.w > 0 && document.visibilityState !== 'hidden' && c && c.streaming !== false && c.description?.playing);
  }

  activity() {
    this.updateLevels();
    this.updateCardStream();
    if (this.viewport.w > 0) this.schedule();
  }

  /** The drawing area (right of the sidebar): what the view, Fit and every screen coordinate are of. */
  measure() {
    const rect = this.stage.getBoundingClientRect();
    this.viewport = { w: rect.width, h: rect.height };
    if (this.crumbs.children.length) this.fitCrumbs();
    // A hidden tab is 0×0: nothing to draw, nothing to stream.
    this.activity();
  }

  layoutOf(level) {
    if (!this.graph) return null;
    // A die's parameters follow its package's pins (`dieFor`): the level around is laid out first.
    if (level !== '' && !this.layouts.has('') && !this.layouts.has(level) && !this.layingTop) this.layoutOf('');
    if (!this.layouts.has(level)) {
      if (level === '') this.layingTop = true;
      try {
        this.layLevel(level);
      } finally {
        if (level === '') this.layingTop = false;
      }
    }
    return this.layouts.get(level) ?? null;
  }

  /**
   * Level `level` laid out into the cache (`layoutOf`). ADR 0047 phase 4:
   * a board level whose structure, options and dies are as when it was last
   * laid out keeps that very layout (a value, the selection, a meter change
   * nothing), and one in which only some instances moved reroutes only
   * their wires (`relayout`, ui/lib/board-memo.js); else a full layout.
   */
  layLevel(level) {
    {
      // ADR 0037, editable insides: a slot's read-only inside (`graph.insides`) too.
      const source = levelData(this.graph, level);
      if (!source) return null;
      const stored = { ...(this.graph.layout?.positions?.[level] ?? {}), ...Object.fromEntries([...(this.moved.get(level) ?? [])].map(([name, at]) => [name, { x: at.x, y: at.y }])) };
      const order = level === '' ? null : (this.dieOrders?.get(level) ?? null);
      const key = `${this.layoutEpoch ?? 0}\n${level === '' ? (this.board?.plate?.key ?? '') : JSON.stringify(order ? [...order] : null)}\n${this.panelText ?? ''}\n${structureKey(source)}`;
      this.lastLaid ??= new Map();
      const prev = this.lastLaid.get(level) ?? null;
      // Kept as it was, the top level's packages still order their dies' parameters (`dieFor` asks only on a full layout).
      if (level === '' && prev?.key === key && prev.orders) {
        this.dieOrders ??= new Map();
        for (const [l, order] of prev.orders) if (!this.dieOrders.has(l)) this.dieOrders.set(l, order);
      }
      // The dies this level is laid around, recorded as it asks for them (`dieFor`).
      const outer = this.diesAsked;
      const dies = new Map();
      this.diesAsked = dies;
      let result;
      try {
        result = relayout(prev, key, stored, () => this.fullLayout(level, source, stored), (was) => [...(was ?? [])].every(([l, sig]) => dieSignature(this.layoutOf(l)) === sig));
      } finally {
        this.diesAsked = outer;
      }
      this.layoutsHow = result.how;
      const orders = level === '' ? (result.how === 'full' ? new Map(this.dieOrders ?? []) : prev.orders) : null;
      this.lastLaid.set(level, { key, stored, layout: result.layout, dies: result.how === 'full' ? dies : prev.dies, orders });
      this.layouts.set(level, result.layout);
    }
  }

  /** Level `level`'s full layout from `source` and its `stored` positions. */
  fullLayout(level, source, stored) {
    // M2.13-2: a composite's box lays its pins out in groups (ui/lib/schematic-groups.js).
    // ADR 0046 §6: the main panel's controls at the top level, each slot's part's in its box or its frame.
    // 2026-10-30: a slot with a part shows it as its face, in its box or at its open frame's top, at the size measured.
    return layout(source, stored, {
      factsOf: (module) => exportFacts(module === '' ? null : levelData(this.graph, module)),
      controls: levelControls(this.graph, level, this.panelControls),
      faces: levelFaces(this.graph, level),
      faceSize: this.faces ? (face) => this.faces.sizeOf(face) : null,
      // ADR 0047 §5–6: the top level is the board under the plate; §7–8 (phase 3): every inside is a die, a board
      // of its own at its natural size, scaled into its package, which takes its shape and pins (`dieFor`).
      board: { ...(level === '' ? (this.board?.option() ?? {}) : { die: true, paramOrder: this.dieOrders?.get(level) ?? null }), dieOf: (node) => this.dieFor(node) },
    });
  }

  /**
   * The die of package `node` (ADR 0047 §7–8): its inside laid out, once,
   * its parameters' strip in the order of the package's top pins (its vias'
   * order) when the package asks first; null without an inside here.
   */
  dieFor(node) {
    const level = insideKey(node);
    if (!levelData(this.graph, level)) return null;
    this.dieOrders ??= new Map();
    if (!this.layouts.has(level) && node.topOrder && !this.dieOrders.has(level)) this.dieOrders.set(level, node.topOrder);
    const die = this.layoutOf(level);
    this.diesAsked?.set(level, dieSignature(die));
    return die;
  }

  rootBounds() {
    return this.layoutOf('')?.bounds ?? { x: 0, y: 0, w: 1, h: 1 };
  }

  /** The whole top level in view on the stage (its composites are closed by Fit itself, `fitTop`). */
  fitAll() {
    return fit(this.rootBounds(), this.viewport, MARGIN_PX);
  }

  /** Fit, 0 and the top breadcrumb: every composite closed, the whole top level in view (M2.13-3). */
  fitTop() {
    this.stopZoom();
    this.pinned = new Set();
    this.setView(this.fitAll());
  }

  /** The view set (a zoom, a pan, Enter, a breadcrumb, Fit): it only moves the view, opening and closing nothing (2026-10-22). */
  setView(view) {
    // The person's (or a command's) view stops a travel where it is.
    this.stopZoom();
    this.view = view;
    this.schedule();
  }

  /** One redraw at the next frame, only when something changed. */
  schedule() {
    if (this.pending || this.viewport.w === 0) return;
    this.pending = true;
    requestAnimationFrame(() => {
      this.pending = false;
      this.render();
    });
  }

  /** The person's zoom by `factor` about screen point `at` (null: the centre): the view only, opening and closing nothing (2026-10-22). */
  zoomBy(factor, at = null) {
    this.stopZoom();
    const about = at ?? { x: this.viewport.w / 2, y: this.viewport.h / 2 };
    this.zoomed(factor, about);
    this.setView(zoomAt(this.view, factor, about));
  }

  /** The person zoomed by `factor` about screen point `at`: zooming out leaves the dies it fades out (`leaveFaded`), zooming in opens those it fades in (`openRisen`), at the next frame. */
  zoomed(factor, at) {
    if (factor < 1) {
      this.zoomedOut = true;
      this.zoomedIn = null;
    } else if (factor > 1) {
      this.zoomedIn = at;
      this.zoomedOut = false;
    }
  }

  /**
   * The wheel (`schematic.zoom`): a mouse's wheel and a pinch zoom about
   * the pointer, a trackpad's two-finger scroll pans (the gesture's kind
   * kept, `WheelKinds`); Shift+wheel pans sideways (`schematic.scroll`).
   * The schematic fills its window, so it owns the wheel (ADR 0034);
   * smaller, in a page, it takes it once clicked. A wheel event it takes
   * never scrolls the page (a non-passive listener).
   */
  wheel(event) {
    if (!takesWheel(this, event)) return;
    event.preventDefault();
    const id = wheelCommand('schematic', event)?.id;
    if (id !== 'schematic.zoom' && id !== 'schematic.scroll') return;
    const kind = id === 'schematic.scroll' ? 'sideways' : this.wheelKinds.kind(event, event.timeStamp);
    const next = wheelView(this.view, event, kind, this.point(event));
    if (next === this.view) return;
    this.closeMenu();
    this.stopZoom();
    this.zoomed(next.k / this.view.k, this.point(event));
    this.setView(next);
  }

  /** Whether this board is the Deck's Engine (`plane`); false where it cannot tell (a stub without attributes). */
  onDeck() {
    try {
      return Boolean(this.hasAttribute?.('plane'));
    } catch {
      return false;
    }
  }

  /**
   * The Deck's wheel (`deckWheelView`): over the whole stage, ahead of a
   * face's control; the plane's zoom lock (`zoomLock`, set by the plane)
   * turns a mouse's wheel into a scroll. Not the standalone schematic's.
   */
  deckWheel(event) {
    if (!this.onDeck() || this.editor.holds(event)) return;
    event.preventDefault();
    event.stopPropagation();
    const kind = event.ctrlKey ? 'pinch' : this.wheelKinds.kind(event, event.timeStamp);
    const at = this.point(event);
    const next = deckWheelView(this.view, event, kind, at, { lock: Boolean(this.zoomLock) });
    if (next === this.view) return;
    this.closeMenu();
    this.stopZoom();
    this.zoomed(next.k / this.view.k, at);
    this.setView(next);
  }

  pinch(event, start) {
    event.preventDefault();
    // The Deck's zoom lock: a pinch zooms nothing.
    if (this.zoomLock && this.onDeck()) return;
    if (start) this.pinchScale = 1;
    this.closeMenu();
    const factor = event.scale / (this.pinchScale || 1);
    this.pinchScale = event.scale;
    if (Number.isFinite(factor) && factor > 0) this.zoomBy(factor, this.point(event));
  }

  /** The `schematic` scope's keys (ui/lib/keys.default.js), then Edit patch's (`schematic_edit`). */
  key(event) {
    // The menu's keys are its own (it stops them too): never the selection's Delete or ⌘Z.
    if (event.composedPath().includes(this.menu.list)) return;
    // A key on a slot face's control (a knob's arrows) is the control's.
    if (this.faces?.owns(event)) return;
    const own = event.composedPath()[0] === this;
    const command = keyCommand('schematic', event)?.id;
    // Edit patch is the child scope: its chords come first, but for the
    // built-in Escape order (a trace, an open composite and the selection go
    // before Edit patch is left).
    if (this.editor.editing) {
      const edit = keyCommand('schematic_edit', event)?.id;
      const cascade = edit === 'schematic_edit.leave' && command === 'schematic.back';
      if (edit && !cascade && this.editor.key(event)) return;
    }
    const back = own && command === 'schematic.back' && !this.editor.placing;
    // Escape (`schematic.back`) ends a trace first (ADR 0030 §1), then
    // closes the innermost open composite in place (2026-10-22; a click
    // that opens one also selects it), then lets the selection go (the Add
    // module browser's Escape is the browser's), then leaves Edit patch.
    if (back && this.tracing) {
      event.preventDefault();
      this.endTrace();
      return;
    }
    if (back && this.drawn && breadcrumbs(this.drawn).length > 1) {
      event.preventDefault();
      this.closeInPlace(breadcrumbs(this.drawn).at(-1).path);
      return;
    }
    // Trace the selection (the part selected last; several pins, such as a collapsed group's, together).
    if (own && command === 'schematic.trace') {
      event.preventDefault();
      if (this.selection) this.startTrace(traceTarget(this.selected));
      else this.say(`Trace: select a pin, a wire or a box first, then press ${shownKeys(keymap(), 'schematic.trace') || 'T'}`);
      return;
    }
    if (back && this.selected.length) {
      event.preventDefault();
      this.select([]);
      return;
    }
    // Every instance and connection of the level shown.
    if (own && command === 'schematic.select_all') {
      event.preventDefault();
      this.selectAll();
      return;
    }
    // Edit patch takes its keys first: Escape leaves edit mode before it
    // goes back out of a level.
    if (this.editor.key(event)) return;
    // Keys of the sidebar's sliders and buttons and the bar's are theirs (an
    // event from the shadow tree reaches this listener retargeted to the host).
    if (!own || !command) return;
    // The context menu from the keyboard, for the selection (else the background).
    if (command === 'schematic.context_menu') {
      event.preventDefault();
      this.keyboardMenu();
      return;
    }
    if (command === 'schematic.back') {
      event.preventDefault();
      return;
    }
    // ADR 0047 §5: Plate, X-ray, Board in turn.
    if (command === 'schematic.layer') {
      event.preventDefault();
      this.board.stepLayer();
      return;
    }
    // Out to the top level as its breadcrumb does, every composite closed.
    if (command === 'schematic.top_level') {
      event.preventDefault();
      this.closeMenu();
      this.goTo('');
      return;
    }
    const view = commandView(this.view, command, this.viewport, this.rootBounds());
    if (view && view.k !== this.view.k && command !== 'schematic.fit') {
      event.preventDefault();
      this.closeMenu();
      this.zoomBy(view.k / this.view.k);
      return;
    }
    if (view) {
      // An arrow or a page pans, as a pointer pan: nothing opens or closes.
      event.preventDefault();
      this.closeMenu();
      this.setView(view);
    }
  }
}

withParts(SignalSchematic, [DrawPart, MarksPart, DepthPart, PointerPart, MenuPart, SidePart, TracePart, LabelsPart, LevelsPart]);

customElements.get('signal-schematic') ?? customElements.define('signal-schematic', SignalSchematic);
