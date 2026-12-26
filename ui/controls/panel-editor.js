// The panel editor (docs/ui-controls.md "Editing a panel", ADR 0026 §4–5):
// <signal-panel>'s Edit layout mode. The panel's content is a tree
// (ui/lib/panel-tree.js) drawn into the page; every change is an operation
// on it (ui/lib/panel-edit.js), checked against the whitelist and written at
// once with `panel.write`, so undo and redo are the versions written. In
// edit mode the controls take no pointer or key (nothing is sent; their
// streams go on), and each card and control shows a frame, a handle and its
// address. ADR 0047 §2: on a plate (`plate` and each card's `place`) a card
// moves on the grid of plate units by dragging it and resizes by the
// corners of the selected card; a drop over another card or beyond the
// plate's sides is refused with a red outline, not pushed (a card moved or
// grown below the plate makes the plate taller). A card whose content grows
// is made taller, never shrunk under its content. A panel without places
// keeps the card grid (a drag changes the order) until Freeze layout writes
// the places it measures. Controls inside a card are ordered and grouped,
// never placed.

import { checkTree, generatedTree, parseContent, splitVersion, versionText } from '../lib/panel-tree.js';
import { editLabels, EditSession, find, growCards, isPlateCard, placeOf, plateCards, setPlace, setPlaces } from '../lib/panel-edit.js';
import { defaultPanel } from '../lib/panel.js';
import { generationOf } from '../lib/opening.js';
import { blocked, drawnBox, freeze, GUTTER, MAX_PLATE, moved as movedPlace, parsePlate, placeText, plateText, PU, resized, snap, tooLarge } from '../lib/plate.js';
import { adopt, loadWhitelist, render } from './panel-editor/content.js';
import { ToolsPart } from './panel-editor/tools.js';
import { PointerPart } from './panel-editor/pointer.js';
import { withParts } from '../lib/with-parts.js';

export { EDITOR_CSS } from './panel-editor/css.js';
export { loadWhitelist, render, adopt, showWritten } from './panel-editor/content.js';
export { inPart } from './panel-editor/pointer.js';

/**
 * One undo history over several panel files (ADR 0046 §5): the host
 * panel's editor and the editors of its open slot cards' parts, each
 * writing its own file. Undo steps back the editor that wrote last, redo
 * the one undone last; with nothing written in this session, the host's
 * own history.
 */
export class SharedHistory {
  constructor(host) {
    this.host = host;
    this.done = [];
    this.undone = [];
    this.used = false;
  }

  /** `editor` wrote a new version. */
  wrote(editor) {
    this.done.push([editor]);
    this.undone = [];
    this.used = true;
  }

  /** The last two writes are one step (ADR 0046 §5: a control moved across a slot card's boundary writes two files). */
  joinLast() {
    if (this.done.length < 2) return;
    const last = this.done.pop();
    this.done.push([...this.done.pop(), ...last]);
  }

  /** Undo (-1) or redo (+1) across the files: a step's writes undone last first. */
  step(direction) {
    const from = direction < 0 ? this.done : this.undone;
    const to = direction < 0 ? this.undone : this.done;
    while (from.length && !from[from.length - 1].some((e) => e.editing)) from.pop();
    const entry = from.pop();
    if (entry) {
      to.push(entry);
      for (const editor of direction < 0 ? [...entry].reverse() : entry) if (editor.editing) editor.stepOwn(direction);
      return;
    }
    // Nothing written across the files in this session: the host's own history.
    if (!this.used) this.host.stepOwn(direction);
  }
}

export class PanelEditor {
  constructor(panel) {
    this.panel = panel;
    this.editing = false;
    this.tree = null;
    this.selected = [];
    this.pending = null;
    /** What it writes against, for the page's session (EditSession). */
    this.session = null;
    this.picked = [];
    this.elements = new Map();
    this.ids = new WeakMap();
    this.trees = new Map();
    this.stops = [];
  }

  get connection() {
    return this.panel.connection;
  }

  $(selector) {
    return this.panel.shadowRoot.querySelector(selector);
  }

  /** Enters edit mode: reads the panel file (its text and base), or takes the generated panel. A refusal says why. */
  async enter() {
    if (this.editing) return null;
    if (!this.connection) return 'No connection to the server';
    const rules = await loadWhitelist();
    const file = this.panel.file ?? 'main.html';
    // ADR 0049: the opening this edit begins in, named by every write of it.
    const generation = generationOf(this.connection);
    const read = await this.connection.request({ type: 'panel.read', file });
    if (!read.planned) return 'The project has no plan: Edit layout writes only what the binding check accepts';
    let tree;
    if (read.exists) {
      if (!read.editable) return `Not editable: ${read.reason}`;
      const parsed = parseContent(read.html, rules, { mode: 'read' });
      // Never stripped: what the whitelist refuses stays, by hand.
      if (parsed.error) return `Not editable here (${parsed.error}); edit the file by hand`;
      tree = parsed.tree;
      // ADR 0047: the plate, on <signal-panel> itself.
      tree.plate = read.plate ?? null;
    } else {
      // ADR 0046: a slot's part starts from its interface parameters.
      tree = this.panel.emptyTree?.() ?? generatedTree(defaultPanel(this.connection.description));
    }
    this.rules = rules;
    this.file = file;
    this.generated = !read.exists;
    this.shownPlate = this.panel.getAttribute?.('plate') ?? null;
    this.session ??= new EditSession((html, plate) => this.readContent(html, plate));
    // The session's history goes on while the file is the version it last
    // wrote (AC7): the tree shown is then that version's, with its ids. It
    // starts at the content as written when that may be written back as it
    // is (ADR 0047: so an undo gives the file back byte for byte), else at
    // its canonical text.
    const text = read.exists && !parseContent(read.html, rules).error ? `${tree.plate ? `plate="${tree.plate}"` : ''}${read.html}` : versionText(tree, rules);
    if (this.session.enter({ ...read, file, generation }, text) && this.trees.has(this.session.history.current)) {
      tree = this.trees.get(this.session.history.current);
    } else {
      this.trees.set(text, tree);
    }
    this.tree = tree;
    this.editing = true;
    this.selected = [];
    this.pending = null;
    this.elements = new Map();
    if (this.generated) this.$('.generated').hidden = true;
    else adopt(this.panel, tree, this.elements);
    this.panel.setAttribute('editing', '');
    this.panel.setAttribute('no-entry', '');
    this.buildTools();
    this.listen();
    this.draw();
    return null;
  }

  /** Leaves edit mode; everything was written already. */
  leave() {
    if (!this.editing) return;
    this.editing = false;
    for (const stop of this.stops.splice(0)) stop();
    this.min?.close();
    this.max?.close();
    this.marker?.remove();
    this.caret?.remove();
    this.panel.removeAttribute('editing');
    this.panel.removeAttribute('no-entry');
    for (const el of this.panel.querySelectorAll('[data-edit], [data-edit-selected]')) {
      el.removeAttribute('data-edit');
      el.removeAttribute('data-edit-selected');
    }
    this.$('.tools').hidden = true;
    this.overlay()?.replaceChildren();
    if (this.generated) {
      // Never written: the generated panel again.
      this.panel.replaceChildren();
      this.panel.setPlate?.(this.shownPlate);
      this.$('.generated').hidden = false;
      this.panel.layOutNow?.();
    }
    this.elements = new Map();
  }

  /** A version's text (its content and plate, `versionText`), remembering its tree (undo draws it with the same elements). */
  remember(tree) {
    const text = versionText(tree, this.rules);
    this.trees.set(text, tree);
    return text;
  }

  /** Another client wrote the panel: take it. */
  written(message) {
    if (!this.editing || message.base === this.session.base) return;
    this.generated = false;
    this.changed(this.session.changed(message), 'Written elsewhere: shown as written');
  }

  /** A panel's content (and its plate) as the session reads it: `{tree, text}` or `{error}`. */
  readContent(html, plate = null) {
    const parsed = parseContent(html, this.rules, { mode: 'read' });
    if (parsed.error) return { error: parsed.error };
    parsed.tree.plate = plate ?? null;
    return { tree: parsed.tree, text: this.remember(parsed.tree) };
  }

  /** Another version is the file (`EditSession.changed`): shown, or writing stopped with why. */
  changed(outcome, note) {
    if (outcome.adopt) {
      this.tree = outcome.adopt;
      this.selected = [];
      this.say(note);
    } else {
      this.say(outcome.blocked);
    }
    if (this.editing) this.draw();
  }

  // Drawing.

  draw() {
    render(this.panel, this.tree, this.rules, this.elements, this.ids, this.panel.attributeValue?.bind(this.panel) ?? null);
    for (const [id, label] of editLabels(this.tree)) {
      const el = this.elements.get(id);
      if (!el) continue;
      el.dataset.edit = label;
      if (this.selected.includes(id)) el.dataset.editSelected = '';
      else delete el.dataset.editSelected;
    }
    // ADR 0047: the plate as the tree has it, laid out at once.
    this.panel.setPlate?.(this.tree.plate ?? null);
    this.panel.layOutNow?.();
    this.drawCorners();
    this.update();
  }

  // The plate (ADR 0047 §2).

  /** The <signal-panel> whose plate this panel is drawn on (a part's: its host's). */
  host() {
    return this.panel.localName === 'signal-panel' ? this.panel : (this.panel.closest?.('signal-panel') ?? null);
  }

  /** The layer the marks are drawn in, over the host's plate (plate px). */
  overlay() {
    return this.host()?.overlay?.() ?? null;
  }

  /** The grid the plate is laid out in: this panel's own (`div.signal-cards`). */
  grid() {
    return this.panel.querySelector?.(':scope > .signal-cards') ?? null;
  }

  /** Where this panel's plate lies on the host's (plate px): its grid's corner. */
  plateOffset() {
    const host = this.host();
    const grid = this.grid();
    if (!host?.plateRect || !grid) return { x: 0, y: 0 };
    const r = host.plateRect(grid);
    if (r.w > 0 || r.h > 0) return { x: r.x, y: r.y };
    // A grid without a box of its own (an open slot card's part, `display: contents`): its cards' corner.
    const cards = [...grid.children].map((c) => host.plateRect(c)).filter((c) => c.w > 0);
    return cards.length ? { x: Math.min(...cards.map((c) => c.x)), y: Math.min(...cards.map((c) => c.y)) } : { x: 0, y: 0 };
  }

  /** A box on this panel's plate (plate px) on the host's plate. */
  onHost(box) {
    const o = this.plateOffset();
    return { x: o.x + box.x, y: o.y + box.y, w: box.w, h: box.h };
  }

  /** The selected card's corners, its resize handles. */
  drawCorners() {
    const layer = this.overlay();
    if (!layer) return;
    for (const c of layer.querySelectorAll(`.corner[data-of="${this.file}"]`)) c.remove();
    const plate = parsePlate(this.tree.plate);
    const id = this.selected.length === 1 ? this.selected[0] : null;
    const found = id ? find(this.tree, id) : null;
    const place = plate && found && isPlateCard(found.node, found.parent) ? placeOf(found.node) : null;
    if (!place) return;
    const box = this.onHost(drawnBox(place));
    for (const [x, y] of [[box.x, box.y], [box.x + box.w, box.y], [box.x, box.y + box.h], [box.x + box.w, box.y + box.h]]) {
      const corner = document.createElement('div');
      corner.className = 'corner';
      corner.dataset.of = this.file;
      Object.assign(corner.style, { left: `${x}px`, top: `${y}px` });
      layer.append(corner);
    }
  }

  /** Where a drag would put a card (`place`), red when refused. */
  showOutline(place, refused) {
    const layer = this.overlay();
    if (!layer) return;
    this.outline ??= Object.assign(document.createElement('div'), { className: 'outline' });
    const box = this.onHost(drawnBox(place));
    Object.assign(this.outline.style, { left: `${box.x}px`, top: `${box.y}px`, width: `${box.w}px`, height: `${box.h}px` });
    this.outline.classList.toggle('refused', Boolean(refused));
    this.outline.title = refused ?? '';
    if (!this.outline.isConnected) layer.append(this.outline);
  }

  /**
   * Freeze layout (ADR 0047 §2): every card's box as laid out now, rounded
   * outward to whole plate units, written as its place, and the plate
   * around them. One undo gives the file back.
   */
  freeze() {
    if (this.tree.plate) return;
    const grids = this.tree.children.filter((c) => c.kind === 'cards');
    if (grids.length !== 1) {
      this.say('Freeze layout places the cards of one grid; this panel has ' + grids.length);
      return;
    }
    const host = this.host();
    const cards = plateCards(this.tree);
    const origin = this.plateOffset();
    const boxes = [];
    for (const { node } of cards) {
      const el = this.elements.get(node.id);
      const box = el?.cardBox?.() ?? el;
      if (!box || !host?.plateRect) {
        this.say('Freeze layout: a card is not drawn; nothing written');
        return;
      }
      // An open slot card: its header and its part's cards (ADR 0046 §5).
      const rects = [box, ...(el.localName === 'signal-slot' ? [...el.querySelectorAll(':scope > .signal-cards > *')] : [])].map((e) => host.plateRect(e)).filter((r) => r.w > 0 && r.h > 0);
      const x = Math.min(...rects.map((r) => r.x));
      const y = Math.min(...rects.map((r) => r.y));
      // Relative to this panel's plate, which an unplaced plate pads by the gutter.
      boxes.push({ x: x - origin.x + GUTTER, y: y - origin.y + GUTTER, w: Math.max(...rects.map((r) => r.x + r.w)) - x, h: Math.max(...rects.map((r) => r.y + r.h)) - y });
    }
    const host_ = this.host();
    const gridWidth = this.grid()?.offsetWidth || Math.max(0, ...boxes.map((b) => b.x + b.w - GUTTER));
    const width = this.panel.localName === 'signal-panel' || !host_ ? undefined : Math.ceil((gridWidth + 2 * GUTTER) / PU);
    const { plate, places } = freeze(boxes, width ? { width } : undefined);
    if (tooLarge(plate)) {
      this.say(`Freeze layout: the panel is ${plate.w} × ${plate.h} units, more than a plate may be (${MAX_PLATE} on a side); nothing written`);
      return;
    }
    const result = setPlaces(this.tree, plate, cards.map((c, i) => [c.node.id, places[i]]));
    if (!result.error) this.say(`Frozen: ${cards.length} cards on a plate of ${plate.w} × ${plate.h} units`);
    this.apply(result);
  }

  /**
   * `tree` with every placed card whose content is taller than its card
   * made taller (and the plate with it), measured as drawn: never shrunk
   * under its content.
   */
  refitted(tree) {
    const plate = parsePlate(tree.plate);
    if (!plate) return tree;
    const previous = this.tree;
    this.tree = tree;
    render(this.panel, tree, this.rules, this.elements, this.ids, this.panel.attributeValue?.bind(this.panel) ?? null);
    this.panel.setPlate?.(tree.plate);
    this.panel.layOutNow?.();
    this.tree = previous;
    const needs = [];
    for (const { node, place } of plateCards(tree)) {
      const el = this.elements.get(node.id);
      if (!place || !el || !(el.clientHeight > 0)) continue;
      const need = Math.ceil((el.scrollHeight + 2 * GUTTER) / PU);
      if (need > place.h) needs.push([node.id, need]);
    }
    // Grown, the cards below pushed down (never overlapping).
    const grown = growCards(tree, needs);
    return grown.error ? tree : grown.tree;
  }

  /**
   * A press on card `subject` on a plate: a drag moves it on the grid, or,
   * from a corner of the selected card, resizes it. Refused drops are
   * outlined red and written never. Whether the press was the plate's.
   */
  plateDown(event, subject) {
    const plate = parsePlate(this.tree.plate);
    const found = plate ? find(this.tree, subject.id) : null;
    const place = found && isPlateCard(subject, found.parent) ? placeOf(subject) : null;
    if (!place) return false;
    const host = this.host();
    const scale = host?.scale || 1;
    const el = this.elements.get(subject.id);
    const r = el?.getBoundingClientRect();
    const near = 12;
    let corner = null;
    if (r && this.selected.length === 1 && this.selected[0] === subject.id) {
      const v = Math.abs(event.clientY - r.top) <= near ? 'n' : Math.abs(event.clientY - r.bottom) <= near ? 's' : '';
      const h = Math.abs(event.clientX - r.left) <= near ? 'w' : Math.abs(event.clientX - r.right) <= near ? 'e' : '';
      if (v && h) corner = v + h;
    }
    const others = plateCards(this.tree).filter((c) => c.node.id !== subject.id).map((c) => c.place);
    // A card goes below the plate's bottom: the plate grows (never past its largest size).
    const room = { w: plate.w, h: MAX_PLATE };
    const start = { x: event.clientX, y: event.clientY };
    let dragging = false;
    let candidate = place;
    let refusal = null;
    const move = (e) => {
      if (!dragging && Math.hypot(e.clientX - start.x, e.clientY - start.y) < 4) return;
      dragging = true;
      const dx = snap(e.clientX - start.x, scale);
      const dy = snap(e.clientY - start.y, scale);
      candidate = corner ? resized(place, corner, dx, dy, room) : movedPlace(place, dx, dy, room);
      refusal = blocked(candidate, others, room);
      this.showOutline(candidate, refusal);
    };
    const up = () => {
      window.removeEventListener('pointermove', move, true);
      window.removeEventListener('pointerup', up, true);
      this.outline?.remove();
      if (!dragging) {
        this.select(subject.id, event.shiftKey);
        return;
      }
      if (refusal) {
        this.say(`Not moved: ${refusal}`);
        return;
      }
      if (placeText(candidate) === placeText(place)) return;
      this.selected = [subject.id];
      const result = setPlace(this.tree, subject.id, candidate);
      if (!result.error && candidate.y + candidate.h > plate.h) result.tree.plate = plateText({ w: plate.w, h: candidate.y + candidate.h });
      this.apply(result);
    };
    window.addEventListener('pointermove', move, true);
    window.addEventListener('pointerup', up, true);
    return true;
  }

  // Writing.

  /** An operation's result: written, or its error said. */
  apply(result) {
    this.pending = null;
    if (result.error) {
      this.say(result.error);
      this.update();
      return;
    }
    this.write(result.tree, 0);
  }

  /** Undo (-1) or redo (+1): across the files when the history is shared (ADR 0046), else this file's. */
  step(direction) {
    if (!this.editing) return;
    if (this.shared) {
      this.shared.step(direction);
      return;
    }
    this.stepOwn(direction);
  }

  /** Undo (-1) or redo (+1) of this file: writes the version before or after. */
  stepOwn(direction) {
    if (!this.editing) return;
    const history = this.session.history;
    const text = direction < 0 ? history.undo() : history.redo();
    if (text === null) return;
    const { plate, html } = splitVersion(text);
    const tree = this.trees.get(text) ?? { ...parseContent(html, this.rules).tree, plate };
    this.pending = null;
    // The version as it was written (ADR 0047: the first one as the file had it).
    this.write(tree, direction, text);
  }

  /**
   * Writes `tree` (`step` 0: a new version; -1 or +1: undo or redo). Checked
   * against the whitelist before sending; shown at once, and the last
   * written version again when the server refuses it. Nothing is sent while
   * the session's writing is stopped (`EditSession.blocked`).
   */
  async write(tree, step, version = null) {
    if (!this.editing) return false;
    // ADR 0047: a placed card is never shorter than its content.
    if (step === 0) tree = this.refitted(tree);
    // ADR 0047: a plate is at most MAX_PLATE units on a side (the server refuses more).
    if (tree.plate && !parsePlate(tree.plate)) {
      this.say(`Not written: the plate would be ${tree.plate.replace(' ', ' × ')} units, more than ${MAX_PLATE} (${MAX_PLATE * PU} px) on a side`);
      this.draw();
      return false;
    }
    const checked = checkTree(tree, this.rules);
    if (checked.error) {
      this.say(`Not written: ${checked.error}`);
      // The refit drew it: the version shown again.
      this.draw();
      return false;
    }
    const html = version ?? this.remember(tree);
    if (html === this.session.history.current && step === 0) {
      this.tree = tree;
      this.draw();
      return false;
    }
    const request = this.session.request(html);
    if (request.refused) {
      this.say(request.refused);
      this.draw();
      return false;
    }
    const previous = this.tree;
    this.tree = tree;
    this.draw();
    try {
      const reply = await this.connection.request(request.message);
      this.session.written(reply, html, step);
      if (step === 0) this.shared?.wrote(this);
      if (this.generated) {
        // ui/main.html exists now: this page shows it (left meanwhile: the
        // generated panel that leave() showed again goes; the written one
        // is drawn by its push).
        this.generated = false;
        this.panel.removeAttribute('generated');
        if (!this.editing) this.$('.generated').hidden = true;
      }
      this.say(step < 0 ? 'Undone: written' : step > 0 ? 'Redone: written' : 'Written');
      this.panel.recheck?.();
    } catch (error) {
      const outcome = this.session.refused(error);
      if (outcome.restore) {
        this.tree = previous;
        this.say(outcome.restore);
      } else {
        if (outcome.blocked) this.tree = previous;
        this.changed(outcome, 'The file changed elsewhere: shown as it is now; nothing was written');
        return false;
      }
      if (this.editing) this.draw();
      return false;
    }
    if (this.editing) this.draw();
    return true;
  }
}

withParts(PanelEditor, [ToolsPart, PointerPart]);
