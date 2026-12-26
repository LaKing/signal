// Edit layout’s presses and drags: a control or a card taken, moved and dropped.
// A part of the panel editor’s class (ui/controls/panel-editor.js `withParts`): `this` is the editor.

import { cardOf, editKey, find, insertionIndex, insertNode, moveCard, moveControl, removeNode } from '../../lib/panel-edit.js';
import { intoPart, outOfPart } from '../../lib/parts.js';

/** Whether `event` is about a slot's part (its content or its own tools): its own editor's, not the host's. */
export function inPart(event, panel) {
  for (const n of event.composedPath?.() ?? []) {
    if (n === panel) return false;
    if (n.nodeType !== 1) continue;
    if (n.dataset?.partTools !== undefined) return true;
    if (n.localName !== 'signal-slot' && n.parentElement?.closest?.('signal-slot')) return true;
  }
  return false;
}

export class PointerPart {
  // Pointer and keys.

  /** The node a pointer or key event in the panel's content is about, or null. */
  nodeOf(event) {
    for (const n of event.composedPath()) {
      if (n === this.panel) return null;
      if (n.nodeType === 1 && this.ids.has(n) && this.panel.contains(n)) return this.ids.get(n);
    }
    return null;
  }

  /** Whether an event comes from the panel's content (not its bar or tools, nor a slot's part, which its own editor takes). */
  inContent(event) {
    if (!this.panel.isPart && inPart(event, this.panel)) return false;
    return event.composedPath().some((n) => n !== this.panel && n.nodeType === 1 && this.panel.contains(n));
  }

  listen() {
    const add = (target, type, fn, options = { capture: true }) => {
      target.addEventListener(type, fn, options);
      this.stops.push(() => target.removeEventListener(type, fn, options));
    };
    // Nothing in the content reaches a control: no value is sent.
    const swallow = (event) => {
      if (!this.inContent(event)) return;
      event.stopPropagation();
      if (event.type !== 'wheel') event.preventDefault();
    };
    for (const type of ['click', 'dblclick', 'wheel', 'pointerup', 'pointermove', 'pointercancel', 'touchstart', 'contextmenu']) add(this.panel, type, swallow, type === 'wheel' ? { capture: true, passive: true } : { capture: true });
    add(this.panel, 'keydown', (event) => {
      if (this.inContent(event) && !editKey(event)) swallow(event);
    });
    add(this.panel, 'pointerdown', (event) => this.down(event));
    // A part's editor shares the host's keys (one history, ADR 0046).
    if (this.panel.isPart) return;
    add(this.panel.ownerDocument, 'keydown', (event) => {
      const action = editKey(event);
      if (!action) return;
      event.preventDefault();
      event.stopPropagation();
      if (action === 'leave') this.panel.setEditing(false);
      else this.step(action === 'undo' ? -1 : 1);
    });
  }

  down(event) {
    if (!this.inContent(event)) return;
    event.stopPropagation();
    event.preventDefault();
    const id = this.nodeOf(event);
    const node = id ? find(this.tree, id)?.node : null;
    // Text, rows and grids select their card; a control or group is itself.
    const subject = !node ? null : node.kind === 'control' || node.kind === 'group' || node.kind === 'card' ? node : cardOf(this.tree, id);
    if (!subject) return;
    // ADR 0047: on a plate a card moves and resizes on the grid.
    if (this.plateDown(event, subject)) return;
    const start = { x: event.clientX, y: event.clientY };
    let dragging = false;
    const move = (e) => {
      if (!dragging && Math.hypot(e.clientX - start.x, e.clientY - start.y) < 4) return;
      dragging = true;
      this.showDrop(subject, this.dropFor(subject, e));
    };
    const up = (e) => {
      window.removeEventListener('pointermove', move, true);
      window.removeEventListener('pointerup', up, true);
      this.marker?.remove();
      this.caret?.remove();
      if (!dragging) {
        this.select(subject.id, event.shiftKey);
        return;
      }
      const drop = this.dropFor(subject, e);
      if (!drop) {
        // ADR 0046 §5: across a slot card's boundary, into the other file.
        if (subject.kind !== 'card') this.dropAcross(subject, e);
        return;
      }
      this.selected = [subject.id];
      if (subject.kind === 'card') this.apply(moveCard(this.tree, subject.id, { cards: drop.into, index: drop.index }));
      else this.apply(moveControl(this.tree, subject.id, drop));
    };
    window.addEventListener('pointermove', move, true);
    window.addEventListener('pointerup', up, true);
  }

  /**
   * The other editor under the pointer of `event` (ADR 0046 §5): from the
   * host, an open slot card's part editor; from a part, the host's (or
   * another slot's part). Null when none is editing there.
   */
  editorAt(event) {
    const root = this.panel.getRootNode?.();
    const under = (typeof root?.elementsFromPoint === 'function' ? root : this.panel.ownerDocument).elementsFromPoint(event.clientX, event.clientY);
    for (const el of under) {
      const slot = el.localName === 'signal-slot' ? el : el.closest?.('signal-slot');
      if (slot && slot !== this.panel && slot.partEditor?.editing && slot.partEditor !== this) return slot.partEditor;
    }
    const host = this.host();
    return this.panel.isPart && host?.editor?.editing ? host.editor : null;
  }

  /** Moves `subject` (a control or group) into the editor under the pointer, its addresses made relative or absolute; one undo step. */
  async dropAcross(subject, event) {
    const other = this.editorAt(event);
    if (!other) return;
    const target = other.dropFor({ id: null, kind: subject.kind, children: [] }, event);
    if (!target) return;
    // Out of a part to the host: absolute; into a part (from the host or another part): relative there.
    let node = subject;
    if (this.panel.isPart) {
      const out = outOfPart(node, this.panel.root);
      if (out.error) return this.say(`Not moved: ${out.error}`);
      node = out.node;
    }
    if (other.panel.isPart) {
      const into = intoPart(node, other.panel.root);
      if (into.error) return this.say(`Not moved: ${into.error}`);
      node = into.node;
    }
    const inserted = insertNode(other.tree, node, target);
    if (inserted.error) return this.say(`Not moved: ${inserted.error}`);
    const removed = removeNode(this.tree, subject.id);
    if (removed.error) return this.say(`Not moved: ${removed.error}`);
    if (!(await other.write(inserted.tree, 0))) return;
    if (await this.write(removed.tree, 0)) this.shared?.joinLast();
    else other.say('Moved in, but not taken out of the other file: undo to take it back');
  }

  select(id, extend) {
    this.pending = null;
    const node = find(this.tree, id);
    const first = find(this.tree, this.selected[0]);
    if (extend && node?.node.kind === 'control' && first?.node.kind === 'control' && first.parent === node.parent) {
      this.selected = this.selected.includes(id) ? this.selected.filter((s) => s !== id) : [...this.selected, id];
    } else {
      this.selected = [id];
    }
    this.say('');
    this.draw();
  }

  /** Where `subject` dropped at the pointer of `event` goes: `{into, index}`, or null. */
  dropFor(subject, event) {
    const point = { x: event.clientX, y: event.clientY };
    // From the panel's own root: in a shadow root (the plane's Edit layout) the document's hit test sees only its host.
    const root = this.panel.getRootNode?.();
    const under = (typeof root?.elementsFromPoint === 'function' ? root : this.panel.ownerDocument).elementsFromPoint(point.x, point.y);
    const nodes = under
      .map((el) => this.ids.get(el))
      .filter(Boolean)
      .map((id) => find(this.tree, id)?.node)
      .filter((n) => n && n.id !== subject.id && !find(subject, n.id));
    const rects = (container) => container.children.map((c) => this.elements.get(c.id)?.getBoundingClientRect()).filter(Boolean);
    if (subject.kind === 'card') {
      const card = nodes.find((n) => n.kind === 'card');
      const grid = nodes.find((n) => n.kind === 'cards') ?? (card ? find(this.tree, card.id).parent : null);
      if (!grid) return null;
      return { into: grid.id, index: insertionIndex(rects(grid), point), rect: this.elements.get(grid.id)?.getBoundingClientRect() };
    }
    let container = nodes.find((n) => n.kind === 'row' || n.kind === 'group' || n.kind === 'card');
    if (!container) return null;
    if (container.kind === 'group' && subject.kind === 'group') container = find(this.tree, container.id).parent;
    if (container.kind === 'card') {
      const row = [...container.children].reverse().find((c) => c.kind === 'row');
      if (row) container = row;
      else return { into: container.id, index: Infinity, rect: this.elements.get(container.id)?.getBoundingClientRect() };
    }
    return { into: container.id, index: insertionIndex(rects(container), point), rect: this.elements.get(container.id)?.getBoundingClientRect() };
  }

  /** The drop's container and place, drawn over the page (fixed, out of the flow: nothing moves). */
  showDrop(subject, drop) {
    if (!drop?.rect) {
      this.marker?.remove();
      this.caret?.remove();
      return;
    }
    this.marker ??= Object.assign(document.createElement('div'), { className: 'marker' });
    this.caret ??= Object.assign(document.createElement('div'), { className: 'caret' });
    const r = drop.rect;
    Object.assign(this.marker.style, { left: `${r.left}px`, top: `${r.top}px`, width: `${r.width}px`, height: `${r.height}px` });
    const container = find(this.tree, drop.into)?.node;
    const children = (container?.children ?? []).filter((c) => c.id !== subject.id);
    const at = Number.isFinite(drop.index) ? container?.children[drop.index] : null;
    const box = (at && this.elements.get(at.id)?.getBoundingClientRect()) ?? null;
    const last = children.length ? this.elements.get(children[children.length - 1].id)?.getBoundingClientRect() : null;
    const caret = box ? { left: box.left - 4, top: box.top, height: box.height } : last ? { left: last.right + 2, top: last.top, height: last.height } : { left: r.left + 4, top: r.top + 4, height: r.height - 8 };
    Object.assign(this.caret.style, { left: `${caret.left}px`, top: `${caret.top}px`, height: `${caret.height}px` });
    // Fixed, so outside the scaled plate (ADR 0047): in the host's shadow root, a part's editor too.
    (this.host() ?? this.panel).shadowRoot.append(this.marker, this.caret);
  }
}
