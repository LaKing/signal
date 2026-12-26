// <signal-app-parameters>.

import { ValueEntry } from '../../controls/entry-field.js';
import { formatFixed } from '../../lib/format.js';
import { dragMessage, fileNote, planUpdate, releaseMessage, resetMessage, rows, shown, structureKey, valuesOf } from '../lib/parameters.js';
import { excludeMessage } from '../lib/snapshots.js';
import { retryMessage, revertMessage, unsavedOf } from '../../lib/unsaved.js';
import { isDiscrete, selectOptions, selectValue, valueLabel } from '../../lib/value-set.js';
import { AppElement, el, failed } from './element.js';

/**
 * The parameter list (the M2.5-2 panel), a card per top-level instance: a
 * slider per parameter (a drag ramps live, the release writes once into
 * project.toml), Reset to default, the base (a double-click on it, or Enter
 * on the slider, types a value: docs/ui-controls.md "Value entry"; a clamp's
 * reason shows where `not in file` does), `not in file`, the effective
 * value while playing, the unsaved mark; a composite's own parameters
 * read-only. Columns have fixed widths; a `describe` with the same
 * structure updates the values in place.
 */
export class SignalAppParameters extends AppElement {
  attach(connection) {
    super.attach(connection);
    this.stops.push(connection.on('describe', (description) => this.described(description)));
    this.stops.push(connection.on('unsaved', (state) => this.showUnsaved(state)));
    if (connection.description) this.described(connection.description);
  }

  disconnectedCallback() {
    this.unsubscribe?.();
    this.unsubscribe = null;
    super.disconnectedCallback();
  }

  /** Each row's failed write: its mark (space always kept), with Retry and Revert. */
  showUnsaved(state) {
    for (const [address, cells] of this.cells ?? []) {
      if (!cells.mark) continue;
      const error = unsavedOf(state, address)?.error ?? null;
      cells.mark.style.visibility = error ? 'visible' : 'hidden';
      cells.mark.title = error ? `Unsaved: ${error}` : '';
    }
  }

  described(description) {
    const list = rows(description);
    const key = structureKey(list);
    const plan = planUpdate(this.shownKey, key, Boolean(this.dragging));
    if (plan === 'defer') {
      this.pending = description;
      return;
    }
    this.pending = null;
    if (plan === 'rebuild') this.build(list, key);
    else this.update(list);
    const addresses = list.flatMap((i) => i.parameters.map((p) => p.address));
    this.stream(addresses, Boolean(description.playing));
    this.showUnsaved(description.unsaved ?? this.connection?.unsaved);
  }

  /** The effective values while playing; subscribed again only when the addresses or playing change. */
  stream(addresses, playing) {
    const key = playing ? JSON.stringify(addresses) : null;
    if (key === this.streamKey) return;
    this.streamKey = key;
    this.unsubscribe?.();
    this.unsubscribe = null;
    for (const cells of this.cells.values()) if (cells.effective) cells.effective.textContent = '';
    if (!key || !addresses.length) return;
    this.unsubscribe = this.connection.subscribe({ stream: 'parameters', addresses, rate: 15 }, (frame) => {
      for (const [address, v] of valuesOf(addresses, frame)) {
        const cells = this.cells.get(address);
        if (cells?.effective) cells.effective.textContent = !Number.isFinite(v.effective) ? '' : cells.values ? valueLabel(cells.values, v.effective, cells.valueSnap) : formatFixed(v.effective, cells.unit);
      }
    });
  }

  build(list, key) {
    this.shownKey = key;
    this.streamKey = undefined;
    this.cells = new Map();
    const columns = () =>
      el('colgroup', {}, ...['name', 'slider', 'base', 'note', 'effective', 'reset', 'snap', 'mark'].map((c) => el('col', { className: `col-${c}` })));
    const cards = list.map((instance) => {
      const table = el('table', { className: 'parameters' }, columns());
      for (const p of instance.parameters) table.append(this.row(p));
      const inner = instance.inner.length
        ? el('details', {}, el('summary', { textContent: 'Inside the composite' }), el('table', { className: 'parameters inner' }, columns(), ...instance.inner.map((p) => this.row(p))))
        : null;
      const title = `${instance.name} (${instance.module})`;
      const card = el('section', { className: 'signal-card wide' }, el('h2', { textContent: title, title }), table, inner);
      // The instance's group: Copy address and Show in from its heading, and what Show in Parameters shows of it.
      card.dataset.address = `/${instance.name}`;
      card.dataset.label = instance.name;
      card.dataset.part = 'instance';
      return card;
    });
    this.replaceChildren(
      ...(cards.length ? cards : [el('section', { className: 'signal-card' }, el('p', { className: 'muted', textContent: 'No parameters: open a project that loads.' }))]),
    );
  }

  /** The values of a list with the shown structure, in place (not the slider being dragged). */
  update(list) {
    for (const p of list.flatMap((i) => [...i.parameters, ...i.inner])) {
      const cells = this.cells.get(p.address);
      if (!cells) continue;
      if (cells.slider && cells.slider !== this.dragging) {
        cells.value = p.base;
        cells.slider.value = isDiscrete(p) ? selectValue(p.values, p.base, p.snap) : String(p.base);
        if (!cells.entry.isOpen) cells.base.textContent = shownValue(p, p.base);
      } else if (!cells.slider) {
        cells.base.textContent = shownValue(p, p.base);
      }
      cells.file = fileNote(p);
      if (!cells.notice) cells.note.textContent = cells.file;
      if (cells.snap) cells.snap.checked = p.inSnapshots !== false;
    }
  }

  row(p) {
    // ADR 0043: a discrete parameter is a selector of its named values; it
    // sends what a slider's release sends (its `input`, then its `change`).
    const slider = isDiscrete(p) ? choice(p) : el('input', { type: 'range', min: String(p.min), max: String(p.max), step: 'any', value: String(p.base), disabled: !p.editable });
    const base = el('td', { className: 'value', textContent: shownValue(p, p.base) });
    const note = el('td', { className: 'muted', textContent: fileNote(p) });
    const effective = el('td', { className: 'value effective' });
    const name = el('td', { className: 'name', textContent: p.name, title: p.name });
    if (!p.editable) {
      this.cells.set(p.address, { base, note, unit: p.unit, values: p.values ?? null, valueSnap: p.snap });
      const tr = el('tr', { className: 'read-only' }, name, el('td', {}, slider), base, note, effective, el('td', { className: 'muted', textContent: 'read-only' }), el('td'), el('td'));
      // The context menu's Copy address and Show in items; nothing to reset.
      tr.dataset.address = p.address;
      tr.dataset.label = p.name;
      tr.dataset.editable = 'false';
      return tr;
    }
    const reset = el('button', { type: 'button', textContent: 'Reset', title: `Reset to default (${shown(p.default, p.unit)})` });
    reset.addEventListener('click', () => this.request(resetMessage(p.address)).catch(failed));
    const retry = el('button', { type: 'button', textContent: 'Retry' });
    retry.addEventListener('click', () => this.request(retryMessage(p.address)).catch(failed));
    const revert = el('button', { type: 'button', textContent: 'Revert' });
    revert.addEventListener('click', () => this.request(revertMessage(p.address)).catch(failed));
    const mark = el('td', { className: 'unsaved', role: 'alert' }, el('span', { textContent: '⚠ ' }), retry, revert);
    mark.style.visibility = 'hidden';
    // ADR 0041 §8: the control's "in snapshots" property, written to project.toml.
    const snap = el('input', { type: 'checkbox', checked: p.inSnapshots !== false, title: 'In snapshots: saved, restored and undone with them' });
    snap.setAttribute('aria-label', `${p.name} in snapshots`);
    snap.addEventListener('change', () => {
      this.request(excludeMessage(p.address, !snap.checked)).catch((error) => {
        snap.checked = !snap.checked;
        failed(error);
      });
    });
    const snapCell = el('td', { className: 'snap' }, el('label', { title: snap.title }, snap, el('span', { className: 'muted', textContent: ' snapshots' })));
    const cells = { slider, base, note, effective, mark, snap, unit: p.unit, values: p.values ?? null, valueSnap: p.snap, value: p.base, file: fileNote(p), notice: null };
    slider.addEventListener('input', () => {
      this.dragging = slider;
      cells.value = Number(slider.value);
      if (!cells.entry.isOpen) base.textContent = shownValue(p, cells.value);
      this.request(dragMessage(p.address, Number(slider.value))).catch(() => {});
    });
    const released = () => {
      if (this.dragging !== slider) return;
      this.dragging = null;
      if (this.pending) this.described(this.pending);
    };
    slider.addEventListener('change', () => {
      released();
      this.request(releaseMessage(p.address, Number(slider.value))).catch(failed);
    });
    slider.addEventListener('pointerup', released);
    slider.addEventListener('pointercancel', released);
    cells.entry = new ValueEntry(base, {
      spec: () => ({ unit: p.unit, range: { min: p.min, max: p.max }, taper: p.taper, kind: p.kind }),
      value: () => cells.value,
      apply: (value) => {
        cells.value = value;
        slider.value = isDiscrete(p) ? selectValue(p.values, value, p.snap) : String(value);
        this.request(dragMessage(p.address, value)).catch(() => {});
        this.request(releaseMessage(p.address, value)).catch(failed);
      },
      note: (text) => {
        cells.notice = text;
        note.textContent = text ?? cells.file;
        note.title = text ?? '';
      },
      closed: () => {
        base.textContent = shownValue(p, cells.value);
      },
      focus: () => slider.focus({ preventScroll: true }),
    });
    slider.addEventListener('keydown', (event) => {
      if (event.key === 'Enter' && cells.entry.open()) event.preventDefault();
    });
    this.cells.set(p.address, cells);
    const tr = el('tr', {}, name, el('td', {}, slider), base, note, effective, el('td', {}, reset), snapCell, mark);
    // The context menu's Reset and Copy address.
    tr.dataset.address = p.address;
    tr.dataset.label = p.name;
    return tr;
  }
}

/** A value as the list shows it: a discrete parameter's name for it (ADR 0043), else the number with its unit. */
function shownValue(p, value) {
  return isDiscrete(p) ? valueLabel(p.values, value, p.snap) : formatFixed(value, p.unit);
}

/** A discrete parameter's selector (ADR 0043): one option per value, named. */
function choice(p) {
  const select = el('select', { disabled: !p.editable });
  for (const option of selectOptions(p.values)) select.append(el('option', { value: option.value, textContent: option.label, title: option.title }));
  select.value = selectValue(p.values, p.base, p.snap);
  select.setAttribute('aria-label', p.name);
  return select;
}
