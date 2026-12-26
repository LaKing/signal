// The piano roll’s presses, drags, wheel and keys.
// A part of <signal-piano-roll>’s class (ui/controls/piano-roll.js `withParts`): `this` is the piano roll.

import { beatToX, clamp, clampScroll, contentHeight, hitNote, hitVelocity, notesInBox, rollKey, snap, snapFloor, velocityAt, xToBeat, yToKey, zoomX, zoomY } from '../../lib/piano-roll-model.js';
import { auditionTarget, keyAt } from '../../lib/audition.js';
import { takesWheel, verticalDelta } from '../base.js';
import { keyCommand, wheelCommand } from '../../lib/keys.js';

const DRAG_PX = 3;

export class InputPart {
  gridEvents() {
    const canvas = this.canvases.grid;
    canvas.addEventListener('pointerdown', (event) => {
      if (event.button !== 0 || this.locked) return;
      this.capture(event);
      const { x, y } = this.local(event, canvas);
      const v = this.view;
      const hit = hitNote(this.model.notes, x, y, v);
      this.cursor = { beat: snapFloor(xToBeat(x, v), this.grid), key: yToKey(y, v) };
      const toggle = event.shiftKey || event.metaKey || event.ctrlKey;
      if (hit) {
        if (toggle) {
          this.model.select([hit.id], { toggle: true });
          if (!this.model.selected.has(hit.id)) {
            this.gesture = null;
            this.redraw();
            return;
          }
        } else if (!this.model.selected.has(hit.id)) this.model.select([hit.id]);
        this.model.beginDrag(hit.part === 'end' ? 'resize' : 'move', hit.id, xToBeat(x, v), yToKey(y, v), { copy: event.altKey && hit.part !== 'end' });
        this.gesture = { kind: 'drag' };
      } else {
        this.gesture = { kind: 'pending', x, y, add: toggle, base: new Set(toggle ? this.model.selected : []) };
      }
      this.redraw();
    });
    canvas.addEventListener('pointermove', (event) => {
      const { x, y } = this.local(event, canvas);
      const g = this.gesture;
      if (!g) {
        this.hover(x, y);
        return;
      }
      this.autoscroll(x, y);
      const v = this.view;
      if (g.kind === 'drag') {
        this.model.dragTo(xToBeat(x, v), yToKey(y, v), { grid: this.grid, free: event.metaKey || event.ctrlKey });
      } else if (g.kind === 'pending' && Math.hypot(x - g.x, y - g.y) > DRAG_PX) {
        g.kind = 'band';
        g.b0 = xToBeat(g.x, v);
        g.k0 = yToKey(g.y, v);
      }
      if (g.kind === 'band') {
        g.b1 = xToBeat(x, v);
        g.k1 = yToKey(y, v);
        const inside = notesInBox(this.model.notes, g.b0, g.b1, g.k0, g.k1);
        this.model.selected = new Set([...g.base, ...inside]);
      }
      this.redraw();
    });
    const end = (event) => {
      const g = this.gesture;
      this.gesture = null;
      if (!g) return;
      if (g.kind === 'drag') {
        if (this.model.endDrag()) this.changed();
        else this.redraw();
      } else if (g.kind === 'pending' && event?.type === 'pointerup' && !g.add) {
        const v = this.view;
        const id = this.model.add(xToBeat(g.x, v), yToKey(g.y, v), { grid: this.grid, velocity: this.lastVelocity ?? 0.8 });
        this.lastAdd = { id, undo: this.model.undoStack.length };
        this.changed();
      } else this.redraw();
    };
    canvas.addEventListener('pointerup', end);
    canvas.addEventListener('pointercancel', end);
    canvas.addEventListener('dblclick', (event) => {
      const { x, y } = this.local(event, canvas);
      const hit = hitNote(this.model.notes, x, y, this.view);
      if (!hit || this.locked) return;
      const added = this.lastAdd;
      this.lastAdd = null;
      if (added?.id === hit.id && added.undo === this.model.undoStack.length) {
        // A double-click on empty grid: the first click's note is taken back
        // (no history left behind; the file's text again, so nothing is written).
        this.model.undo();
        this.model.redoStack.pop();
        this.changed();
      } else if (this.model.remove([hit.id])) this.changed();
    });
  }

  // ------------------------------------------------ the keys play (ADR 0039)

  keysEvents() {
    const canvas = this.canvases.keys;
    canvas.addEventListener('pointerdown', (event) => {
      if (event.button !== 0) return;
      const { x, y } = this.local(event, canvas);
      const hit = keyAt(x, y, this.view, canvas.clientWidth);
      if (!hit) return;
      this.capture(event);
      this.release();
      this.press(hit, event.pointerId);
    });
    canvas.addEventListener('pointermove', (event) => {
      const held = this.pressed;
      if (!held || held.pointerId !== event.pointerId) {
        canvas.style.cursor = 'pointer';
        return;
      }
      const { x, y } = this.local(event, canvas);
      const hit = keyAt(clamp(x, 0, canvas.clientWidth), y, this.view, canvas.clientWidth);
      if (!hit || hit.key === held.key) return;
      // A slide: the new key first, so the voice goes on legato; then the old one's off (the sequencer ignores it).
      this.press(hit, event.pointerId);
      this.sendNote(held, false);
    });
    const end = (event) => {
      if (this.pressed?.pointerId === event.pointerId) this.release();
    };
    canvas.addEventListener('pointerup', end);
    canvas.addEventListener('pointercancel', end);
    canvas.addEventListener('lostpointercapture', end);
  }

  /** Where the live notes go (ui/lib/audition.js), or null. */
  auditionAddress() {
    return auditionTarget({ audition: this.getAttribute('audition'), positionBind: this.getAttribute('position-bind') }, this.connection?.description);
  }

  /** Sounds `hit` (`{key, velocity}`) and lights its key. */
  press(hit, pointerId) {
    this.pressed = { ...hit, pointerId, address: this.auditionAddress(), connection: this.connection };
    this.sendNote(this.pressed, true);
    this.redraw();
  }

  /** Ends the held note, if any. */
  release() {
    const held = this.pressed;
    if (!held) return;
    this.pressed = null;
    this.sendNote(held, false);
    this.redraw();
  }

  /**
   * A note on or off through the connection it was pressed on; silent when
   * nothing plays or nothing takes it. A refused note off (the Controller's
   * queue full) is sent once more 100 ms later, unless that key is held
   * again by then; if that fails too, the server still holds it for this
   * client and ends it when the client goes (docs/ui-protocol.md "note").
   */
  sendNote({ key, velocity, address, connection }, on, retry = !on) {
    if (!address || typeof connection?.note !== 'function') return;
    Promise.resolve(connection.note(address, key, on ? { velocity, on } : { on })).catch((error) => {
      if (!retry || error?.code === 'closed') return;
      setTimeout(() => {
        const again = this.pressed;
        if (again?.key === key && again.address === address && again.connection === connection) return;
        this.sendNote({ key, address, connection }, false, false);
      }, 100);
    });
  }

  hover(x, y) {
    const hit = hitNote(this.model.notes, x, y, this.view);
    this.canvases.grid.style.cursor = hit ? (hit.part === 'end' ? 'ew-resize' : 'grab') : 'crosshair';
  }

  /** While dragging outside the grid: scroll towards the pointer. */
  autoscroll(x, y) {
    const v = this.view;
    const dx = x < 0 ? x : x > v.width ? x - v.width : 0;
    const dy = y < 0 ? y : y > v.height ? y - v.height : 0;
    if (dx || dy) this.view = clampScroll({ ...v, scrollX: v.scrollX + dx * 0.5, scrollY: v.scrollY + dy * 0.5 }, this.totalBeats());
  }

  velocityEvents() {
    const canvas = this.canvases.velocity;
    canvas.addEventListener('pointerdown', (event) => {
      if (event.button !== 0 || this.locked) return;
      const { x, y } = this.local(event, canvas);
      const id = hitVelocity(this.model.notes, x, this.view, this.model.selected);
      if (id === null) return;
      this.capture(event);
      this.model.beginVelocity(id);
      this.model.velocityTo(velocityAt(y, canvas.clientHeight));
      this.gesture = { kind: 'velocity' };
      this.redraw();
    });
    canvas.addEventListener('pointermove', (event) => {
      const { x, y } = this.local(event, canvas);
      if (this.gesture?.kind !== 'velocity') {
        canvas.style.cursor = hitVelocity(this.model.notes, x, this.view, this.model.selected) === null ? 'default' : 'ns-resize';
        return;
      }
      this.model.velocityTo(velocityAt(y, canvas.clientHeight));
      this.redraw();
    });
    const end = () => {
      if (this.gesture?.kind !== 'velocity') return;
      this.gesture = null;
      const anchor = this.model.drag?.anchor;
      if (this.model.endDrag()) {
        const note = anchor && this.model.byId(anchor.id);
        if (note) this.lastVelocity = note.velocity;
        this.changed();
      } else this.redraw();
    };
    canvas.addEventListener('pointerup', end);
    canvas.addEventListener('pointercancel', end);
  }

  rulerEvents() {
    const canvas = this.canvases.ruler;
    const nearEnd = (x) => Math.abs(beatToX(this.model.length, this.view) - x) <= 6;
    canvas.addEventListener('pointerdown', (event) => {
      if (event.button !== 0 || this.locked) return;
      const { x } = this.local(event, canvas);
      if (!nearEnd(x)) return;
      this.capture(event);
      this.gesture = { kind: 'loop', before: this.model.snapshot() };
    });
    canvas.addEventListener('pointermove', (event) => {
      const { x } = this.local(event, canvas);
      if (this.gesture?.kind !== 'loop') {
        canvas.style.cursor = nearEnd(x) ? 'ew-resize' : 'default';
        return;
      }
      this.model.length = Math.max(1, snap(xToBeat(x, this.view), 1));
      this.redraw();
    });
    const end = () => {
      const g = this.gesture;
      if (g?.kind !== 'loop') return;
      this.gesture = null;
      if (this.model.length !== g.before.length) {
        this.model.remember(g.before);
        this.changed();
      }
    };
    canvas.addEventListener('pointerup', end);
    canvas.addEventListener('pointercancel', end);
  }

  scrollbarEvents() {
    for (const [selector, axis] of [['.hbar', 'x'], ['.vbar', 'y']]) {
      const bar = this.$(selector);
      bar.addEventListener('pointerdown', (event) => {
        event.stopPropagation();
        bar.setPointerCapture?.(event.pointerId);
        bar.classList.add('active');
        this.barDrag = { axis, at: axis === 'x' ? event.clientX : event.clientY, scroll: axis === 'x' ? this.view.scrollX : this.view.scrollY };
      });
      bar.addEventListener('pointermove', (event) => {
        const d = this.barDrag;
        if (!d || d.axis !== axis) return;
        const v = this.view;
        const now = axis === 'x' ? event.clientX : event.clientY;
        const content = axis === 'x' ? this.totalBeats() * v.beatPx : contentHeight(v);
        const size = axis === 'x' ? v.width : v.height;
        const scroll = d.scroll + ((now - d.at) * content) / size;
        this.view = clampScroll({ ...v, [axis === 'x' ? 'scrollX' : 'scrollY']: scroll }, this.totalBeats());
        this.redraw();
      });
      const end = () => {
        this.barDrag = null;
        bar.classList.remove('active');
      };
      bar.addEventListener('pointerup', end);
      bar.addEventListener('pointercancel', end);
    }
  }

  /**
   * The wheel scrolls and zooms inside only while the roll owns it (a click
   * or the focus, or the wheel modifier held: ADR 0034); otherwise the page
   * scrolls past it. Inside, it never runs on into the page.
   */
  onWheel(event, where) {
    if (!takesWheel(this, event)) return;
    event.preventDefault();
    const scale = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 200 : 1;
    const dx = event.deltaX * scale;
    const dy = event.deltaY * scale;
    // Shift on a Mac with a mouse turns the wheel's delta into deltaX; a sideways swipe never zooms.
    const delta = verticalDelta(event) * scale;
    const at = this.local(event, this.canvases.grid);
    const total = this.totalBeats();
    const command = wheelCommand('piano_roll', event)?.id;
    if (command === 'piano_roll.zoom_time') {
      this.view = zoomX(this.view, Math.exp(-delta * 0.0025), clamp(at.x, 0, this.view.width), total);
    } else if (command === 'piano_roll.zoom_keys') {
      this.view = zoomY(this.view, Math.exp(-delta * 0.0025), clamp(at.y, 0, this.view.height), total);
    } else if (command === 'piano_roll.scroll_time' || (command === 'piano_roll.scroll' && (where === 'ruler' || where === 'velocity'))) {
      this.view = clampScroll({ ...this.view, scrollX: this.view.scrollX + (dx || dy) }, total);
    } else if (command === 'piano_roll.scroll') {
      this.view = clampScroll({ ...this.view, scrollX: this.view.scrollX + dx, scrollY: this.view.scrollY + dy }, total);
    } else {
      return;
    }
    this.redraw();
  }

  /** The `piano_roll` scope's keys (ui/lib/keys.default.js); the loop field's keys are its own. */
  onKey(event) {
    const target = event.composedPath?.()[0];
    if (target && (target.tagName === 'INPUT' || target.tagName === 'SELECT')) return false;
    const command = keyCommand('piano_roll', event)?.id;
    if (!command) return false;
    const total = () => this.totalBeats();
    const view = {
      'piano_roll.zoom_in': () => zoomX(this.view, 1.25, this.view.width / 2, total()),
      'piano_roll.zoom_out': () => zoomX(this.view, 1 / 1.25, this.view.width / 2, total()),
      'piano_roll.page_up': () => clampScroll({ ...this.view, scrollY: this.view.scrollY - this.view.height * 0.875 }, total()),
      'piano_roll.page_down': () => clampScroll({ ...this.view, scrollY: this.view.scrollY + this.view.height * 0.875 }, total()),
      'piano_roll.start': () => clampScroll({ ...this.view, scrollX: 0 }, total()),
      'piano_roll.end': () => clampScroll({ ...this.view, scrollX: total() * this.view.beatPx }, total()),
    }[command];
    if (view) {
      this.view = view();
      this.redraw();
      return true;
    }
    if (this.locked) return false;
    if (command === 'piano_roll.add_note') {
      // A note at the cursor (the last pressed place, else the playhead on C4), and the cursor after it.
      const at = this.cursor ?? { beat: snapFloor(this.playhead() ?? 0, this.grid), key: 60 };
      const id = this.model.add(at.beat, at.key, { grid: this.grid, velocity: this.lastVelocity ?? 0.8 });
      const added = this.model.byId(id);
      this.cursor = { beat: added.start + added.length, key: at.key };
      this.changed();
      return true;
    }
    const result = rollKey(this.model, event, this.grid, command);
    if (result === null) return false;
    if (result === true) this.changed();
    else this.redraw();
    return true;
  }
}
