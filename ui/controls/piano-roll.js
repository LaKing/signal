// <signal-piano-roll>: edits a `notes` pattern (ADR 0028 §2, §7) on a
// canvas: a keyboard strip, a ruler with the loop's end, a bar/beat/snap
// grid, notes coloured by velocity, a velocity lane, and a playhead from
// the `position` property (beats, from a sequencer's `position` output
// through `position-bind`, ui/lib/playhead.js). The geometry, snap, hit-testing, edits
// and undo history are ui/lib/piano-roll-model.js (no DOM); the file text
// is ui/lib/pattern-text.js.
//
// Interface: `.value` (the pattern object), `.text` (its file text), a
// `change` event (bubbling, composed; `detail` the new pattern) after every
// edit, never after setting `.value` or `.text`. With `pattern="<name>"` and
// a connection offering `readPattern`/`writePattern` (ui/lib/pattern-sync.js,
// ADR 0028 §7), it loads that pattern on connect and writes every edit
// (debounced, on the last base).
//
// Pointer: click on empty grid adds a note of the last length (drag from
// empty grid: a rubber band, Shift adds to the selection); drag a note to
// move it (snapped, both axes; Alt drags copies), its right edge to resize;
// Shift/⌘-click toggles a note in the selection; double-click deletes; the
// velocity lane's bars drag the selection's velocities; the loop's end
// drags on the ruler. Wheel scrolls (Shift: horizontal); ⌘/Ctrl+wheel (and a
// pinch) zooms time about the pointer, Alt+wheel zooms the keys. Keys:
// arrows move the selection (↑↓ a semitone, Shift an octave, ←→ one snap),
// Delete removes, ⌘A, ⌘D duplicates, ⌘Z / ⇧⌘Z, Escape, = and - zoom; Enter
// adds a note at the cursor (the last place pressed) and moves past it.
// A double-click on empty grid adds nothing (the first click's note is
// taken back). While a `pattern` is first read, nothing can be edited.
//
// The keys play (ADR 0039): a press on the keyboard strip sounds that key
// on the instrument the roll's sequencer drives while it is held (pointer
// capture; sliding over the keys moves the note, legato), louder towards
// the key's tip, the key lit. The note goes, through the connection's
// `note`, to the `audition` attribute's event input, else the `audition`
// of the sequencer `position-bind` follows, else of the project's only
// `std.note_seq` (ui/lib/audition.js). It is live only: nothing is written.

import { canSyncPatterns, PatternSync, shortNotice } from '../lib/pattern-sync.js';
import { playheadAddress, playheadStream } from '../lib/playhead.js';
import { parsePattern, PatternError, serializePattern, validatePattern } from '../lib/pattern-text.js';
import { centreKey, clamp, clampScroll, makeView, PianoRollModel, SNAPS, ZOOM, zoomX, zoomY } from '../lib/piano-roll-model.js';
import { parseNumber } from '../lib/entry.js';
import { registerWheel, SignalElement } from './base.js';
import { ariaShortcuts } from '../lib/keys.js';
import { InputPart } from './piano-roll/input.js';
import { DrawPart } from './piano-roll/draw.js';
import { withParts } from '../lib/with-parts.js';

const KEYS_W = 64;

const RULER_H = 26;

const VEL_H = 84;

/** The canvas colours; each can be set as a custom property on the control. */
const COLORS = {
  '--signal-roll-bg': '#1b1e24',
  '--signal-roll-row': '#21252d',
  '--signal-roll-row-black': '#1a1d23',
  '--signal-roll-line': '#262a33',
  '--signal-roll-octave': '#3a404c',
  '--signal-roll-beat': '#30353f',
  '--signal-roll-bar': '#4a5160',
  '--signal-roll-sub': '#252930',
  '--signal-roll-outside': 'rgba(0, 0, 0, 0.32)',
  '--signal-roll-note-hue': '196',
  '--signal-roll-selected': '#ffcf6b',
  '--signal-roll-playhead': '#ffb74d',
  '--signal-roll-loop': '#4fc3f7',
};

export class SignalPianoRoll extends SignalElement {
  static role = 'application';

  static observedAttributes = ['pattern', 'label', 'snap', 'beats-per-bar', 'position', 'position-bind', 'wheel', 'audition'];

  static resubscribe = ['pattern', 'position-bind'];

  static css = `
:host { display: block; height: var(--signal-piano-roll-height, 460px); min-width: 320px; background: var(--signal-panel, #1f232b); border-radius: 8px; overflow: hidden; }
.roll { display: flex; flex-direction: column; height: 100%; }
.toolbar { display: flex; align-items: center; gap: 10px; padding: 6px 10px; border-bottom: 1px solid #111317; background: linear-gradient(#272b33, #22262d); flex: none; flex-wrap: wrap; }
.toolbar .title { font-weight: 600; letter-spacing: 0.06em; text-transform: uppercase; color: var(--signal-fg, #d6dbe4); margin-right: 4px; }
.toolbar label { display: inline-flex; align-items: center; gap: 5px; color: var(--signal-muted, #8a93a3); }
.toolbar select, .toolbar input { font: inherit; color: var(--signal-fg, #d6dbe4); background: #15171c; border: 1px solid #353b46; border-radius: 4px; padding: 2px 4px; height: 22px; box-sizing: border-box; }
.toolbar input { width: 4.5em; font-variant-numeric: tabular-nums; }
.group { display: inline-flex; border: 1px solid #353b46; border-radius: 4px; overflow: hidden; }
.group button { font: inherit; min-width: 24px; height: 20px; padding: 0 6px; color: var(--signal-fg, #d6dbe4); background: #2b3039; border: 0; border-left: 1px solid #353b46; cursor: pointer; }
.group button:first-child { border-left: 0; }
.group button:hover { background: #343a45; }
.group button:disabled { color: #5a6170; cursor: default; background: #2b3039; }
.group button[aria-pressed="true"] { background: #3b4656; color: #fff; }
.spacer { flex: 1; }
.status { color: var(--signal-muted, #8a93a3); font-variant-numeric: tabular-nums; white-space: nowrap; }
.notice { color: var(--signal-unsaved, #ffb74d); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; max-width: 40ch; }
.notice-full { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
.body { flex: 1; min-height: 0; display: grid; grid-template-columns: ${KEYS_W}px 1fr; grid-template-rows: ${RULER_H}px 1fr ${VEL_H}px; }
:host([no-velocity]) .body { grid-template-rows: ${RULER_H}px 1fr 0; }
.corner { background: #23272e; border-right: 1px solid #111317; border-bottom: 1px solid #111317; display: flex; align-items: center; justify-content: center; color: #6c7484; font-size: 10px; }
.cell { position: relative; min-width: 0; min-height: 0; overflow: hidden; }
canvas { position: absolute; inset: 0; width: 100%; height: 100%; display: block; }
.vel-label { background: #1d2026; border-right: 1px solid #111317; border-top: 1px solid #111317; color: #6c7484; font-size: 10px; letter-spacing: 0.08em; display: flex; align-items: flex-start; justify-content: center; padding-top: 6px; box-sizing: border-box; }
.vel { border-top: 1px solid #111317; }
.bar { position: absolute; background: rgba(255,255,255,0.18); border-radius: 3px; cursor: default; }
.bar:hover, .bar.active { background: rgba(255,255,255,0.32); }
.hbar { bottom: 2px; height: 6px; }
.vbar { right: 2px; width: 6px; }
`;

  constructor() {
    super();
    this.model = new PianoRollModel();
    this.view = makeView();
    this.positionBeats = null;
    this.gesture = null;
    this.sync = null;
    this.colors = { ...COLORS };
    this.placed = false;
    this.frame = 0;
  }

  // ------------------------------------------------ the interface

  get value() {
    return this.model.pattern();
  }

  set value(pattern) {
    checked(pattern, 'notes');
    this.model.load(pattern);
    // A new pattern is shown from its start, its notes in view.
    this.placed = false;
    if (this.view.width > 0 && this.canvases) this.place();
    this.redraw();
  }

  get text() {
    return serializePattern(this.value);
  }

  set text(text) {
    this.value = parsePattern(text);
  }

  /** The playhead in beats (shown modulo the loop), or null for none. */
  get position() {
    return this.positionBeats;
  }

  set position(beats) {
    const v = beats === null || beats === undefined || beats === '' ? null : Number(beats);
    this.positionBeats = Number.isFinite(v) ? v : null;
    this.requestDraw();
  }

  get grid() {
    const label = this.getAttribute('snap') ?? this.snapLabel ?? '1/16';
    return (SNAPS.find((s) => s.label === label) ?? SNAPS[2]).beats;
  }

  get beatsPerBar() {
    const n = Number(this.getAttribute('beats-per-bar'));
    return Number.isInteger(n) && n > 0 ? n : 4;
  }

  attributeChangedCallback(name, previous, value) {
    if (name === 'position') this.position = value;
    super.attributeChangedCallback(name, previous, value);
  }

  // ------------------------------------------------ DOM

  template() {
    const snaps = SNAPS.map((s) => `<option value="${s.label}">${s.label}</option>`).join('');
    return `<div class="roll" part="roll">
  <div class="toolbar">
    <span class="title"></span>
    <label>Snap <select class="snap" aria-label="Snap">${snaps}</select></label>
    <label>Loop <input class="length" type="text" inputmode="decimal" spellcheck="false" autocomplete="off" aria-label="Loop length in beats" title="Loop length in beats; ↑↓ step by one"> beats</label>
    <span class="group" role="group" aria-label="Zoom time"><button class="zx-out" title="Zoom out (time)">−</button><button class="zx-in" title="Zoom in (time)">+</button></span>
    <span class="group" role="group" aria-label="Zoom keys"><button class="zy-out" title="Smaller keys">▾</button><button class="zy-in" title="Taller keys">▴</button></span>
    <span class="group"><button class="fit" title="Fit the loop">Fit</button></span>
    <span class="group"><button class="undo" title="Undo (⌘Z)">↶</button><button class="redo" title="Redo (⇧⌘Z)">↷</button></span>
    <span class="group"><button class="velocity-toggle" aria-pressed="true" title="Velocity lane">Vel</button></span>
    <span class="spacer"></span>
    <span class="notice" aria-hidden="true"></span><span class="notice-full" role="status"></span>
    <span class="status"></span>
  </div>
  <div class="body">
    <div class="corner"></div>
    <div class="cell"><canvas class="ruler" part="ruler"></canvas></div>
    <div class="cell"><canvas class="keys" part="keys"></canvas></div>
    <div class="cell gridcell"><canvas class="grid" part="grid"></canvas><div class="bar hbar"></div><div class="bar vbar"></div></div>
    <div class="vel-label">VEL</div>
    <div class="cell vel"><canvas class="velocity" part="velocity"></canvas></div>
  </div>
</div>`;
  }

  setup() {
    const $ = (s) => this.$(s);
    this.canvases = { ruler: $('.ruler'), keys: $('.keys'), grid: $('.grid'), velocity: $('.velocity') };
    const snapSelect = $('.snap');
    snapSelect.value = this.getAttribute('snap') ?? '1/16';
    snapSelect.addEventListener('change', () => {
      this.snapLabel = snapSelect.value;
      if (this.hasAttribute('snap')) this.setAttribute('snap', snapSelect.value);
      this.redraw();
    });
    const length = $('.length');
    // Typed as text, not `type="number"`: WebKit's number field drops a
    // decimal comma; `parseNumber` takes `8,5` and `8.5` alike (snapped to
    // whole beats). ↑↓ step by one beat, as the number field did.
    const setLoop = (beats) => {
      if (this.locked) this.redraw();
      else if (beats !== null && beats > 0 && this.model.setLength(beats, 1)) this.changed();
      else this.redraw();
    };
    length.addEventListener('change', () => {
      setLoop(parseNumber(length.value));
      // The loop as it is now (snapped, or kept when the text was no number).
      length.value = String(this.model.length);
    });
    length.addEventListener('keydown', (event) => {
      const step = { ArrowUp: 1, ArrowDown: -1 }[event.key];
      if (step === undefined) return;
      event.preventDefault();
      setLoop(Math.max(1, (parseNumber(length.value) ?? this.model.length) + step));
      length.value = String(this.model.length);
    });
    const zoom = (axis, factor) => {
      this.view = axis === 'x' ? zoomX(this.view, factor, this.view.width / 2, this.totalBeats()) : zoomY(this.view, factor, this.view.height / 2, this.totalBeats());
      this.redraw();
    };
    $('.zx-out').addEventListener('click', () => zoom('x', 1 / 1.25));
    $('.zx-in').addEventListener('click', () => zoom('x', 1.25));
    $('.zy-out').addEventListener('click', () => zoom('y', 1 / 1.2));
    $('.zy-in').addEventListener('click', () => zoom('y', 1.2));
    $('.fit').addEventListener('click', () => this.fit());
    $('.undo').addEventListener('click', () => !this.locked && this.model.undo() && this.changed());
    $('.redo').addEventListener('click', () => !this.locked && this.model.redo() && this.changed());
    $('.velocity-toggle').addEventListener('click', () => {
      this.toggleAttribute('no-velocity');
      this.redraw();
    });
    for (const button of this.shadowRoot.querySelectorAll('button')) {
      button.addEventListener('pointerdown', (event) => event.stopPropagation());
    }
    this.gridEvents();
    this.keysEvents();
    this.velocityEvents();
    this.rulerEvents();
    this.scrollbarEvents();
    for (const [name, canvas] of Object.entries(this.canvases)) {
      canvas.addEventListener('wheel', (event) => this.onWheel(event, name), { passive: false });
    }
    registerWheel(this);
    this.resizer = new ResizeObserver(() => this.resized());
    this.resizer.observe($('.gridcell'));
    this.resizer.observe($('.velocity'));
  }

  connectedCallback() {
    super.connectedCallback();
    this.readColors();
    this.resized();
    // A zoomed plane came to rest (\`signal-rescale\`): drawn again at the scale it is seen at.
    this.rescaled ??= () => {
      this.measureSeen();
      this.requestDraw();
    };
    this.measureSeen();
    document.addEventListener('signal-rescale', this.rescaled);
  }

  disconnectedCallback() {
    document.removeEventListener('signal-rescale', this.rescaled);
    this.release();
    super.disconnectedCallback();
    cancelAnimationFrame(this.frame);
    this.frame = 0;
  }

  /** The scale the roll is seen at (a zoomed plane's transform), read once now. */
  measureSeen() {
    const grid = this.canvases?.grid;
    const w = grid?.clientWidth ?? 0;
    const seen = w > 0 ? grid.getBoundingClientRect().width / w : 1;
    this.seenScale = Number.isFinite(seen) && seen > 0 ? seen : 1;
  }

  readColors() {
    if (typeof getComputedStyle !== 'function') return;
    const style = getComputedStyle(this);
    for (const name of Object.keys(COLORS)) {
      const v = style.getPropertyValue(name).trim();
      this.colors[name] = v || COLORS[name];
    }
  }

  resized() {
    // Layout px, not screen px: the panel's plate may be scaled (ADR 0047).
    const grid = this.canvases?.grid;
    if (!grid || grid.clientWidth === 0) return;
    this.view = clampScroll({ ...this.view, width: grid.clientWidth, height: grid.clientHeight }, this.totalBeats());
    if (!this.placed) this.place();
    this.redraw();
  }

  /** The first view of a pattern: the loop fits, the notes (or C4) centred. */
  place() {
    this.placed = true;
    const notes = this.model.notes;
    const keys = notes.map((n) => n.key);
    const lo = keys.length ? Math.min(...keys) : 54;
    const hi = keys.length ? Math.max(...keys) : 66;
    const mid = (lo + hi) / 2;
    // Rows tall enough to read, the notes' range (and a little room) in view when it can be.
    this.view = { ...this.view, rowPx: clamp(Math.floor(this.view.height / (hi - lo + 5)), 12, 18) };
    this.fit(false);
    this.view = centreKey(this.view, Math.round(mid), this.totalBeats());
  }

  fit(draw = true) {
    const beats = Math.max(this.model.length, 1);
    const beatPx = clamp((this.view.width - 8) / beats, ZOOM.minBeat, ZOOM.maxBeat);
    this.view = clampScroll({ ...this.view, beatPx, scrollX: 0 }, this.totalBeats());
    if (draw) this.redraw();
  }

  /** How far the content reaches: the loop, the last note, and a bar more, or the viewport. */
  totalBeats() {
    const last = this.model.notes.reduce((m, n) => Math.max(m, n.start + n.length), 0);
    const bar = this.beatsPerBar;
    const beats = Math.ceil((Math.max(this.model.length, last) + bar) / bar) * bar;
    return Math.max(beats, this.view.width / this.view.beatPx);
  }

  /** Viewport coordinates of a pointer over `canvas`. */
  local(event, canvas) {
    const box = canvas.getBoundingClientRect();
    // In layout px: the panel's plate may be scaled by a transform (ADR 0047).
    const sx = box.width > 0 && canvas.clientWidth > 0 ? canvas.clientWidth / box.width : 1;
    const sy = box.height > 0 && canvas.clientHeight > 0 ? canvas.clientHeight / box.height : 1;
    return { x: (event.clientX - box.left) * sx, y: (event.clientY - box.top) * sy };
  }

  /** Captures the pointer on the part pressed, so its own listeners follow the drag; focuses the control. */
  capture(event) {
    this.focus({ preventScroll: true });
    try {
      event.currentTarget?.setPointerCapture(event.pointerId);
    } catch {
      // A synthetic or already released pointer: the drag still works.
    }
  }

  // ------------------------------------------------ editing

  /** An edit happened: redraw, tell the page, write through the adapter. */
  changed() {
    this.redraw();
    const pattern = this.value;
    let text = null;
    try {
      text = serializePattern(pattern);
    } catch (error) {
      // Never thrown at the page: the edit is shown, said to be invalid and not written.
      this.notice = `not written: ${error.message}`;
    }
    if (text !== null && !this.sync && this.notice?.startsWith('not written')) this.notice = null;
    this.dispatchEvent(new CustomEvent('change', { detail: pattern, bubbles: true, composed: true }));
    if (text !== null) this.sync?.edited(text, pattern);
  }

  /** Waiting for the pattern's first read: no edits until it is shown (ui/lib/pattern-sync.js). */
  get locked() {
    return Boolean(this.sync && !this.sync.loaded);
  }

  // ------------------------------------------------ the adapter (ADR 0028 §7)

  streams(connection) {
    // A key held on the connection before: let go there.
    this.release();
    this.sync?.close();
    this.sync = null;
    const playhead = this.playheadStreams(connection);
    const name = this.getAttribute('pattern');
    if (!name || !canSyncPatterns(connection)) return playhead;
    let shown = false;
    const sync = new PatternSync({
      name,
      connection,
      kind: 'notes',
      onLoad: (pattern) => {
        // The file's version replaces what is shown: a drag in progress ends
        // here (its pointer moves nothing more), so it cannot put back what
        // the file changed. The history starts again from the file.
        this.model.drag = null;
        this.gesture = null;
        this.lastAdd = null;
        this.model.load(pattern);
        // The file's first version is placed as a new `.value` is (its loop
        // fits, its notes in view), not left in the view of the empty
        // pattern shown while it was read; a later reload keeps the view.
        if (!shown) {
          shown = true;
          this.placed = false;
          if (this.view?.width > 0 && this.canvases) this.place();
        }
        this.redraw();
      },
      onNotice: (text) => {
        this.notice = text;
        this.redraw();
      },
    });
    this.sync = sync;
    const stopStart = sync.start();
    return [
      ...playhead,
      () => {
        stopStart();
        sync.close(); // drains what is pending
        if (this.sync === sync) this.sync = null;
      },
    ];
  }

  /** `position-bind`: the playhead follows that signal output (ui/lib/playhead.js); writes nothing. */
  playheadStreams(connection) {
    this.playheadProblem = null;
    const port = playheadAddress(this.getAttribute('position-bind'));
    if (!port) return [];
    const stop = playheadStream(connection, port, (beats) => (this.position = beats), {
      element: this,
      onProblem: (text) => {
        this.playheadProblem = text;
        this.redraw();
      },
    });
    return [
      () => {
        stop();
        this.position = null;
      },
    ];
  }

  flush() {
    this.sync?.flush();
  }

  // ------------------------------------------------ drawing

  /** Updates the toolbar now and the canvases on the next frame. */
  redraw() {
    this.requestDraw();
  }

  requestDraw() {
    if (this.frame || typeof requestAnimationFrame !== 'function') return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.draw();
    });
  }

  update() {
    this.requestDraw();
  }

  /** The toolbar's text and state and the ARIA attributes, once per frame. */
  updateToolbar() {
    if (!this.shadowRoot?.firstChild) return;
    const $ = (s) => this.$(s);
    $('.title').textContent = this.getAttribute('label') ?? this.getAttribute('pattern') ?? 'Notes';
    const length = $('.length');
    if (this.shadowRoot.activeElement !== length) length.value = String(this.model.length);
    const snapSelect = $('.snap');
    const label = this.getAttribute('snap') ?? this.snapLabel;
    if (label && snapSelect.value !== label) snapSelect.value = label;
    $('.undo').disabled = !this.model.canUndo;
    $('.redo').disabled = !this.model.canRedo;
    $('.velocity-toggle').setAttribute('aria-pressed', String(!this.hasAttribute('no-velocity')));
    const n = this.model.notes.length;
    const s = this.model.selected.size;
    $('.status').textContent = `${n} note${n === 1 ? '' : 's'}${s ? ` · ${s} selected` : ''}`;
    const notice = this.notice ?? this.playheadProblem ?? '';
    $('.notice').textContent = shortNotice(notice);
    $('.notice').title = notice;
    $('.notice-full').textContent = notice;
    const aria = `${this.getAttribute('label') ?? 'piano roll'}: ${n} notes, loop ${this.model.length} beats${this.locked ? ' (loading)' : ''}`;
    if (this.getAttribute('aria-label') !== aria) this.setAttribute('aria-label', aria);
    // The keymap's, unless the page's author gave its own.
    if (!this.hasAttribute('aria-keyshortcuts') || this.ownAriaKeys) {
      this.setAttribute('aria-keyshortcuts', ariaShortcuts('piano_roll'));
      this.ownAriaKeys = true;
    }
    $('.roll').toggleAttribute('aria-busy', this.locked);
  }
}

withParts(SignalPianoRoll, [InputPart, DrawPart]);

/** Throws a PatternError unless `pattern` is a valid pattern of `kind`. */
function checked(pattern, kind) {
  if (pattern?.kind !== kind) throw new PatternError(`expected a "${kind}" pattern, not ${JSON.stringify(pattern?.kind)}`);
  const problems = validatePattern(pattern);
  if (problems.length) throw new PatternError(problems[0].message);
}

customElements.get('signal-piano-roll') ?? customElements.define('signal-piano-roll', SignalPianoRoll);
