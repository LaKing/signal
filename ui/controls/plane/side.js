// The plane’s selection, its sidebar and its keys.
// A part of <signal-plane>’s class (ui/controls/plane.js `withParts`): `this` is the plane.

import { CONTROL_BAND, scrollStack, WIRING_BAND } from '../../lib/plane-zoom.js';
import { norm, selectionKeys } from '../../lib/plane-engine-edit.js';
import { selectionNet } from '../../lib/plane-net.js';
import { planeSidebar } from '../../lib/plane-sidebar.js';
import { isPressable, isTextField } from '../keyboard.js';
import { keyCommand } from '../../lib/keys.js';
import { bindAddresses } from '../base.js';
import { html, KEY_ZOOM, LAYERS, selectedId } from './shared.js';

export class SidePart {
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
}
