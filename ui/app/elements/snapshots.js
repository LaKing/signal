// <signal-app-snapshots>.

import { ariaShortcuts, keyCommand, keymap, shownKeys } from '../../lib/keys.js';
import { autoScroll, countText, deletedText, deleteMessage, deletePrompt, dragDrop, dragOver, dragStart, entries, exists, hasUndo, keyMove, listMessage, listProblem, MAX_NAME, moveMessage, overwritePrompt, refusalText, restoredText, restoreMessage, savedText, saveMessage, snapshotName, transitionMessage, transitionOf, transitionText, transitionValue, undoMessage, undoneText } from '../lib/snapshots.js';
import { AppElement, el } from './element.js';

/**
 * The project's snapshots (ADR 0041), a card of the Parameters tab: a name
 * field with Save (Enter in the field saves), then a row per snapshot with
 * Restore and Delete. Saving under a name in use asks "Replace?" and
 * Delete asks first (Cancel focused, Escape cancels). Every request carries
 * the list's `base`, so another writer's change meanwhile is a conflict
 * and the list is read again. The list follows the server's pushes, a
 * reload of the files and another project; the last outcome shows in a
 * line of fixed height.
 */
export class SignalAppSnapshots extends AppElement {
  connectedCallback() {
    if (!this.firstChild) {
      this.list = null;
      this.field = el('input', { name: 'snapshot', type: 'text', placeholder: 'snapshot name', spellcheck: false, maxLength: MAX_NAME * 2, size: 32 });
      this.field.setAttribute('aria-label', 'Snapshot name');
      const save = el('button', { type: 'submit', textContent: 'Save', title: 'Save every parameter’s value under this name' });
      const form = el('form', { className: 'snapshot-save' }, this.field, save);
      form.addEventListener('submit', (event) => {
        event.preventDefault();
        this.save(this.field.value);
      });
      this.undo = el('button', { type: 'button', className: 'snapshot-undo', textContent: 'Undo restore', title: 'Put back the values the last restore replaced (again: redo it)' });
      this.undo.addEventListener('click', () => this.undoRestore());
      form.append(this.undo);
      // ADR 0041 §10: the project's snapshot transition time, written on Enter or when the field is left.
      this.transition = el('input', { name: 'transition', type: 'text', inputMode: 'numeric', size: 6, spellcheck: false, value: '0' });
      this.transition.setAttribute('aria-label', 'Snapshot transition time in milliseconds');
      const transitionLabel = el('label', { className: 'snapshot-transition', title: 'How long a restore moves each control to its value; stepped controls switch at the start; 0: at once' }, 'Transition ', this.transition, ' ms');
      // Enter leaves the field, and `change` alone sends (never twice).
      this.transition.addEventListener('keydown', (event) => {
        if (event.key === 'Enter') {
          event.preventDefault();
          this.transition.blur();
        }
      });
      this.transition.addEventListener('change', () => this.setTransition());
      form.append(transitionLabel);
      this.rows = el('ul', { className: 'snapshots' });
      this.line = el('div', { className: 'snapshot-line line', role: 'status' });
      this.prompt = el('dialog', { className: 'prompt' });
      this.append(form, this.rows, this.line, this.prompt);
      this.draw();
    }
    super.connectedCallback();
  }

  attach(connection) {
    super.attach(connection);
    this.stops.push(connection.on('snapshots', (list) => this.show(list)));
    // The files changed (an editor, another writer) or another project opened.
    this.stops.push(connection.on('reload', () => this.refresh()));
    this.stops.push(connection.on('app', () => this.refresh()));
    // Stopped, the folder's watch pushes `graph` (not `reload`) after an edit.
    this.stops.push(connection.on('graph', () => this.refresh()));
  }

  opened() {
    this.refresh();
  }

  refresh() {
    this.request(listMessage()).then(
      (list) => this.show(list),
      (error) => this.show(null, error),
    );
  }

  show(list, error = null) {
    // A drag lets go when the list changes underneath it.
    if (this.drag && (list?.base ?? null) !== this.drag.base) this.endDrag();
    this.list = list;
    this.problem = list ? null : error;
    this.draw();
  }

  say(text, warn = false) {
    this.line.textContent = text ?? '';
    this.line.title = text ?? '';
    this.line.classList.toggle('warn', Boolean(warn));
  }

  draw() {
    if (document.activeElement !== this.transition) this.transition.value = String(transitionOf(this.list));
    // Its place is kept whether or not there is something to undo ("Stable layout").
    this.undo.style.visibility = hasUndo(this.list) ? 'visible' : 'hidden';
    const rows = entries(this.list);
    // A rebuild keeps the focused row focused (by name: it may have moved).
    const active = document.activeElement;
    const focused = this.focusName ?? (active?.matches?.('li.snapshot-row') ? active.dataset.name : undefined);
    const keys = ariaShortcuts('snapshot_list');
    const shown = [shownKeys(keymap(), 'snapshot_list.move_up'), shownKeys(keymap(), 'snapshot_list.move_down')].filter(Boolean).join(' or ');
    this.rows.replaceChildren(
      ...rows.map(({ name, count }, index) => {
        const restore = el('button', { type: 'button', textContent: 'Restore', title: `Write “${name}”’s values into project.toml and play them` });
        restore.addEventListener('click', () => this.restore(name));
        const remove = el('button', { type: 'button', textContent: 'Delete', title: `Delete “${name}”` });
        remove.addEventListener('click', () => this.remove(name));
        // ADR 0041 §9: a handle to drag the row by, and the row itself
        // focusable for Alt+ArrowUp / Alt+ArrowDown (snapshot_list scope).
        const handle = el('span', { className: 'snapshot-handle', textContent: '⋮⋮', title: `Drag to move${shown ? `; or focus the row and press ${shown}` : ''}` });
        handle.setAttribute('aria-label', `Move ${name}`);
        handle.setAttribute('role', 'img');
        const li = el('li', { className: 'snapshot-row', tabIndex: 0 }, handle, el('span', { className: 'snapshot-name', textContent: name, title: name }), el('span', { className: 'muted snapshot-count', textContent: countText(count) }), restore, remove);
        li.dataset.name = name;
        li.setAttribute('aria-label', `${name}, place ${index + 1} of ${rows.length}`);
        if (keys) li.setAttribute('aria-keyshortcuts', keys);
        li.addEventListener('keydown', (event) => {
          // The row itself, not its Restore or Delete button.
          if (event.target !== li) return;
          const to = keyMove(keyCommand('snapshot_list', event)?.id, index, rows.length);
          if (to === null) return;
          event.preventDefault();
          event.stopPropagation();
          this.move(name, to);
        });
        // ADR 0041 §9: a drag by pointer events from the handle only
        // (Signal.app's WebView passes no HTML5 drop to the page).
        handle.addEventListener('pointerdown', (event) => {
          if (event.button !== 0 || this.drag) return;
          const drag = dragStart(this.list, name);
          if (!drag) return;
          event.preventDefault();
          handle.setPointerCapture?.(event.pointerId);
          this.drag = { ...drag, pointerId: event.pointerId, handle };
          li.classList.add('dragging');
          this.escape = (key) => {
            if (key.key === 'Escape') {
              key.preventDefault();
              this.endDrag();
            }
          };
          window.addEventListener('keydown', this.escape, true);
        });
        handle.addEventListener('pointermove', (event) => {
          if (!this.drag || event.pointerId !== this.drag.pointerId) return;
          const rowEls = [...this.rows.querySelectorAll('li.snapshot-row')];
          this.drag = { ...this.drag, ...dragOver(this.drag, rowEls.map((r) => r.getBoundingClientRect()), event.clientY) };
          this.clearDrop();
          const target = this.drag.target;
          if (target) rowEls[target.over]?.classList.add(target.after ? 'drop-after' : 'drop-before');
          // The view scrolls when the pointer nears its edge.
          const view = this.closest('.tab-scroll');
          if (view) {
            const box = view.getBoundingClientRect();
            const step = autoScroll(event.clientY, box.top, box.bottom);
            if (step) view.scrollBy(0, step);
          }
        });
        handle.addEventListener('pointerup', (event) => {
          if (!this.drag || event.pointerId !== this.drag.pointerId) return;
          const message = dragDrop(this.drag, this.list);
          this.endDrag();
          if (message) this.send(message);
        });
        handle.addEventListener('pointercancel', () => this.endDrag());
        return li;
      }),
    );
    // The moved row keeps the focus (a keyboard move rebuilds the rows).
    if (focused !== undefined) {
      const row = [...this.rows.querySelectorAll('li.snapshot-row')].find((r) => r.dataset.name === focused);
      row?.focus();
    }
    this.focusName = undefined;
    if (!rows.length) {
      const text = this.list ? 'No snapshots yet: type a name and Save.' : listProblem(this.problem);
      this.rows.append(el('li', { className: this.problem && this.problem.code !== 'no-project' ? 'warn' : 'muted', textContent: text, title: text }));
    }
  }

  /** The refusal said, and the list read again after a conflict. */
  refused(error) {
    this.say(refusalText(error), true);
    if (error?.code === 'conflict') this.refresh();
  }

  async save(raw) {
    const { name, error } = snapshotName(raw);
    if (error) {
      this.say(error, true);
      this.field.focus();
      return;
    }
    const base = this.list ? (this.list.base ?? null) : undefined;
    const overwrite = exists(this.list, name);
    if (overwrite && (await this.ask(overwritePrompt(name))) !== 'confirm') return;
    try {
      const reply = await this.request(saveMessage(name, { overwrite, base }));
      this.say(savedText(reply));
      this.field.value = '';
    } catch (refusal) {
      this.refused(refusal);
    }
  }

  async restore(name) {
    try {
      const reply = await this.request(restoreMessage(name, this.list?.base ?? undefined));
      const { text, warn } = restoredText(reply);
      this.say(text, warn);
    } catch (refusal) {
      this.refused(refusal);
    }
  }

  /** Writes the Transition field's value, if it changed and is not already on its way (`snapshot.transition`). */
  async setTransition() {
    const { ms, error } = transitionValue(this.transition.value);
    if (error) {
      this.say(error, true);
      return;
    }
    if (ms === transitionOf(this.list) || ms === this.transitionPending) return;
    this.transitionPending = ms;
    try {
      const reply = await this.request(transitionMessage(ms, this.list?.base ?? undefined));
      this.say(transitionText(reply.ms));
    } catch (refusal) {
      this.refused(refusal);
    } finally {
      this.transitionPending = undefined;
    }
  }

  /** The drop indicator off every row. */
  clearDrop() {
    for (const row of this.rows.querySelectorAll('.drop-before, .drop-after')) row.classList.remove('drop-before', 'drop-after');
  }

  /** Ends a drag (dropped, cancelled, or the list changed): the drop line and the capture go. */
  endDrag() {
    const drag = this.drag;
    this.drag = null;
    if (!drag) return;
    if (drag.handle?.hasPointerCapture?.(drag.pointerId)) drag.handle.releasePointerCapture(drag.pointerId);
    drag.handle?.closest('li')?.classList.remove('dragging');
    this.clearDrop();
    if (this.escape) window.removeEventListener('keydown', this.escape, true);
    this.escape = null;
  }

  /** `snapshot.move` of `name` to place `to` (the keyboard); the list comes back in the reply (and as a push). */
  move(name, to) {
    this.focusName = document.activeElement?.matches?.('li.snapshot-row') ? name : undefined;
    return this.send(moveMessage(name, to, this.list?.base ?? undefined));
  }

  /** Sends a `snapshot.move` message and shows the list it gives. */
  async send(message) {
    const name = message.name;
    try {
      const reply = await this.request(message);
      this.show({ ...this.list, ...reply, type: 'snapshots' });
      this.say(`Moved “${name}” to place ${reply.index + 1}.`);
    } catch (refusal) {
      this.focusName = undefined;
      this.refused(refusal);
    }
  }

  async undoRestore() {
    try {
      const reply = await this.request(undoMessage(this.list?.base ?? undefined));
      const { text, warn } = undoneText(reply);
      this.say(text, warn);
    } catch (refusal) {
      this.refused(refusal);
    }
  }

  async remove(name) {
    if ((await this.ask(deletePrompt(name))) !== 'confirm') return;
    try {
      const reply = await this.request(deleteMessage(name, this.list?.base ?? undefined));
      this.say(deletedText(reply));
    } catch (refusal) {
      this.refused(refusal);
    }
  }

  /** A confirmation in the page: resolves to the id of the button chosen (`cancel` on Escape). */
  ask({ text, buttons }) {
    return new Promise((resolve) => {
      const shown = buttons.map((b) => {
        const button = el('button', { type: 'button', textContent: b.label });
        button.addEventListener('click', () => this.prompt.close(b.id));
        return button;
      });
      this.prompt.replaceChildren(el('p', { textContent: text }), el('div', { className: 'buttons' }, ...shown));
      this.prompt.returnValue = 'cancel';
      this.prompt.addEventListener('close', () => resolve(this.prompt.returnValue || 'cancel'), { once: true });
      this.prompt.showModal();
      shown[0].focus();
    });
  }
}
