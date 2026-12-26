// <signal-app-context-menu>, and Show in another tab.

import { claimMenus, ContextMenu, focusable } from '../../controls/context-menu.js';
import { resetMessage } from '../lib/parameters.js';
import { restartRequest } from '../lib/power.js';
import { contextItems, keepsSystemMenu } from '../lib/context.js';
import { FLASH_CLASS, FLASH_CSS, FLASH_MS, placesOf, subjectOf } from '../lib/show-in.js';
import { AppElement, failed } from './element.js';

/**
 * The context menu (owner's request, 2026-10-16), in place of the WebView's
 * own: on the schematic, the schematic's items for what was clicked (its
 * `contextMenu`, 2026-10-17); on a front panel of the plane, its card's
 * (Edit layout at the Stack level, Move to another window: the plane's
 * `contextMenu`, ADR 0032, 0051); on a control bound to a parameter, Reset
 * to default and Copy address; then Restart from Files and the other tabs. A
 * text field keeps the system's menu (Cut, Copy, Paste). One per page. The element is
 * ui/controls/context-menu.js's, as the schematic's own in a browser.
 */
export class SignalAppContextMenu extends AppElement {
  connectedCallback() {
    if (!this.firstChild) {
      this.menu = new ContextMenu({ label: 'Signal' });
      this.list = this.menu.list;
      this.append(this.list);
      this.unlisten = SignalAppContextMenu.listen(document, null);
      this.closer = (event) => {
        if (this.menu.isOpen && !event.composedPath().includes(this.list)) this.close();
      };
      this.escape = (event) => event.key === 'Escape' && this.close();
      window.addEventListener('pointerdown', this.closer, true);
      window.addEventListener('keydown', this.escape);
      window.addEventListener('blur', () => this.close());
    }
    super.connectedCallback();
  }

  disconnectedCallback() {
    this.unlisten?.();
    window.removeEventListener('pointerdown', this.closer, true);
    window.removeEventListener('keydown', this.escape);
    super.disconnectedCallback();
  }

  /**
   * Right clicks in `doc` (this page's, or the panel frame's: `frame`);
   * returns the remover. Taken as they bubble, so what swallows them first
   * keeps them (the panel editor's edit mode). The document is claimed
   * (`claimMenus`): the schematic opens no menu of its own there and gives
   * its items to this one.
   */
  static listen(doc, frame) {
    const open = (event) => {
      const target = event.composedPath?.()[0] ?? event.target;
      if (keepsSystemMenu(target)) return;
      // A right click on the open menu itself rebuilds nothing.
      const list = document.querySelector('signal-app-context-menu')?.list;
      if (list && event.composedPath?.().includes(list)) {
        event.preventDefault();
        return;
      }
      event.preventDefault();
      const offset = frame?.getBoundingClientRect() ?? { left: 0, top: 0 };
      document.querySelector('signal-app-context-menu')?.show(event, offset);
    };
    const close = () => document.querySelector('signal-app-context-menu')?.close();
    doc.addEventListener('contextmenu', open);
    const unclaim = claimMenus(doc);
    if (frame) doc.addEventListener('pointerdown', close, true);
    return () => {
      unclaim();
      doc.removeEventListener('contextmenu', open);
      if (frame) doc.removeEventListener('pointerdown', close, true);
    };
  }

  /** The parameter control under the click, if any: `{ address, label, editable }`. */
  static control(event) {
    for (const node of event.composedPath?.() ?? []) {
      if (node?.binding?.address) {
        return { address: node.binding.address, label: node.getAttribute?.('label') ?? '', editable: true };
      }
      // A schematic part (M2.9-1) has an address to copy, nothing to reset.
      // A parameter row (read-only inside a composite) or an instance's group of them.
      if (node?.dataset?.address) {
        return { address: node.dataset.address, label: node.dataset.label ?? '', editable: node.dataset.editable !== 'false', part: ['schematic', 'instance'].includes(node.dataset.part) };
      }
    }
    return null;
  }

  /**
   * The menu of an element under the click that has one (`contextMenu(event,
   * close)`: <signal-schematic>), `{items, act(id), closed()}`, or null.
   */
  static part(event, close) {
    for (const node of event.composedPath?.() ?? []) {
      if (typeof node?.contextMenu !== 'function') continue;
      const menu = node.contextMenu(event, close);
      if (menu) return menu;
    }
    return null;
  }

  show(event, offset) {
    const toolbar = document.querySelector('signal-app-toolbar');
    this.close();
    const part = SignalAppContextMenu.part(event, () => this.close());
    // An element's items after a control's own (`withControl`: the plane's Show Instrument over a knob), or in their place.
    const control = part && !part.withControl ? null : SignalAppContextMenu.control(event);
    const subject = subjectOf({ hit: part?.hit ?? null, control });
    const items = contextItems({
      part: part?.withControl ? null : part?.items,
      extra: part?.withControl ? part.items : null,
      control,
      power: (toolbar?.power?.power ?? 'on') === 'on',
      tab: toolbar?.tab ?? null,
      places: subject ? placesOf(subject, shownAddresses(subject)) : null,
    });
    // The focus goes back where the click was (duck-typed: the panel frame's nodes are of another realm).
    const back = event.composedPath?.().find(focusable) ?? null;
    // Nothing to offer (the background, with no subject): no menu at all.
    if (!items.length) return this.close();
    this.menu.show(items, {
      x: event.clientX + offset.left,
      y: event.clientY + offset.top,
      pick: (id) => this.run(id, control, toolbar, part, subject),
      closed: () => part?.closed?.(),
      back,
    });
  }

  close() {
    this.menu?.close();
  }

  run(id, control, toolbar, part, subject = null) {
    if (id.startsWith('part:')) part?.act(id.slice(5));
    else if (id === 'reset' && control) this.request(resetMessage(control.address)).catch(failed);
    else if (id === 'copy-address' && control) navigator.clipboard?.writeText(control.address).catch(failed);
    else if (id === 'restart') this.request(restartRequest()).catch(failed);
    else if (id.startsWith('tab:')) toolbar?.select(id.slice(4));
    else if (id.startsWith('show:') && subject) showIn(id.slice(5), subject, toolbar);
  }
}

// Show in Panel, Parameters, Schematic (the owner's, 2026-10-29; the
// items, ./lib/show-in.js): the tab shown, what the subject is there
// brought into view and flashed.

/** The plane (ADR 0051) and the parameter list. */
function views() {
  return {
    plane: document.querySelector('signal-plane'),
    parameters: document.querySelector('signal-app-parameters'),
  };
}

/** The addresses each view has, for `placesOf`: the plane's front panels' bound controls, the parameter rows and groups. */
function shownAddresses() {
  const { plane, parameters } = views();
  return {
    plane: plane?.shownAddresses?.() ?? [],
    parameters: [...(parameters?.querySelectorAll('[data-address]') ?? [])].map((e) => e.dataset.address),
  };
}

function showIn(tab, subject, toolbar) {
  const place = placesOf(subject, shownAddresses(subject))[tab];
  if (place.reason) return;
  toolbar?.select(tab);
  const { plane, parameters } = views();
  const wanted = new Set(place.addresses);
  if (tab === 'plane') {
    // ADR 0051: the Stack holding it focused and scrolled to it, the control (an instance's: its card) marked.
    flash(plane?.reveal?.(place.addresses, place.whole) ?? [], false);
  } else if (tab === 'parameters') {
    const rows = [...(parameters?.querySelectorAll('[data-address]') ?? [])].filter((e) => wanted.has(e.dataset.address));
    for (const row of rows) {
      const details = row.closest('details');
      if (details) details.open = true;
    }
    flash(rows);
  }
}

/**
 * `elements` scrolled to (the first; not with `scroll` false: the plane
 * brings them into view itself) and marked for a moment (`FLASH_CSS`, put
 * once into their document, or the shadow root that holds them).
 */
function flash(elements, scroll = true) {
  const list = [...new Set(elements)];
  if (!list.length) return;
  for (const element of list) {
    const doc = element.ownerDocument;
    const root = element.getRootNode?.() ?? doc;
    const holder = root === doc ? doc.head : root;
    if (!holder.querySelector?.('#signal-shown-flash-style')) {
      const style = doc.createElement('style');
      style.id = 'signal-shown-flash-style';
      style.textContent = FLASH_CSS;
      holder.append(style);
    }
    clearTimeout(element.signalShownTimer);
    element.classList.remove(FLASH_CLASS);
    void element.offsetWidth; // the animation again, if it was running
    element.classList.add(FLASH_CLASS);
    element.signalShownTimer = setTimeout(() => element.classList.remove(FLASH_CLASS), FLASH_MS);
  }
  if (!scroll) return;
  const reduced = list[0].ownerDocument.defaultView?.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
  list[0].scrollIntoView({ block: 'center', inline: 'nearest', behavior: reduced ? 'auto' : 'smooth' });
}
