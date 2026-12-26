// The plane’s context menu, its Edit layout and the cards other windows hold (ADR 0032).
// A part of <signal-plane>’s class (ui/controls/plane.js `withParts`): `this` is the plane.

import { faceAttribute } from '../../lib/schematic-face.js';
import { isCardEntry } from '../../lib/plane-file.js';
import { toPlane } from '../../lib/plane-zoom.js';
import { engineSubject, removeOps } from '../../lib/plane-engine-edit.js';
import { cardMenu, cardsOf, menuMessage } from '../../app/lib/cards.js';
import { HELD_PANEL_CSS } from './css.js';
import { html, show } from './shared.js';

export class MenuPart {
  // Edit layout (ADR 0051 §6, §9: the front panels' layout is edited at the Stack level).

  /**
   * Opens Edit layout over the plane: the panel editor of `ui/main.html`
   * (a `<signal-panel file="main.html">` entered) filling the stage, in a
   * shadow root with the panel's style sheets. ADR 0053: this page holds
   * the session token, so the panel is never loaded here as a page or a
   * frame; the editor draws its written content within the whitelist
   * (`panel.read`, `parseContent`), as the front panels are drawn, and the
   * panel's scripts never run. Everything it writes is written at once
   * (`panel.write`) and comes back to the front panels as `panel.written`.
   * Done, the editor's own switch or Escape closes it.
   */
  editLayout() {
    if (this.editing || !this.stage) return;
    const overlay = html('div', { className: 'editor' });
    const body = html('div', { className: 'editor-body' });
    const shadow = body.attachShadow({ mode: 'open' });
    const links = this.sheets.map((href) => Object.assign(document.createElement('link'), { rel: 'stylesheet', href }));
    const panel = document.createElement('signal-panel');
    panel.setAttribute('file', 'main.html');
    // Its relative URLs (skins) from the panel's page, as the front panels resolve them.
    panel.attributeValue = (name, value) => faceAttribute(name, value, '', this.base);
    // The bar's Edit layout button is the one switch: the panel's own bar shows only while a write failed (its Retry all, Revert all).
    const css = `signal-panel { display: block; min-height: 100%; }\nsignal-panel::part(bar) { display: none; }\n:host(.unsaved) signal-panel::part(bar) { display: flex; }\n${this.rootCss ?? ''}`;
    shadow.append(...links, html('style', { textContent: css }), panel);
    overlay.append(body);
    this.stage.append(overlay);
    const editing = { overlay, body, panel, entered: false, stop: null };
    this.editing = editing;
    this.editButton?.setAttribute('aria-pressed', 'true');
    this.barKey = null;
    this.enterEditLayout(editing);
  }

  /** The editor entered as soon as it has a plan to check against; its leaving closes the overlay. */
  enterEditLayout(editing) {
    const { panel } = editing;
    const started = Date.now();
    const attempt = () => {
      if (this.editing !== editing) return;
      const edit = panel.shadowRoot?.querySelector?.('.edit');
      if (edit?.getAttribute('aria-disabled') !== 'false') {
        if (Date.now() - started < 10000) requestAnimationFrame(attempt);
        else this.say('Edit layout: the panel could not be edited (no plan yet?)');
        return;
      }
      if (typeof MutationObserver === 'function') {
        const observer = new MutationObserver(() => {
          if (panel.hasAttribute('editing')) editing.entered = true;
          else if (editing.entered) this.closeEditLayout();
        });
        observer.observe(panel, { attributes: true, attributeFilter: ['editing'] });
        // A failed write shows the panel's bar (its unsaved note and Retry all) until it is settled.
        const unsaved = panel.shadowRoot?.querySelector?.('.unsaved');
        const shown = () => editing.body.classList.toggle('unsaved', unsaved?.style.visibility === 'visible');
        const watch = new MutationObserver(shown);
        if (unsaved) watch.observe(unsaved, { attributes: true, attributeFilter: ['style'] });
        shown();
        editing.stop = () => {
          observer.disconnect();
          watch.disconnect();
        };
      }
      panel.setEditing?.(true);
    };
    attempt();
  }

  /** Whether `event` is on the Edit layout or the sidebar over the plane (the plane underneath takes nothing of it). */
  overEditor(event) {
    const path = event.composedPath?.() ?? [];
    return Boolean((this.editing && path.includes(this.editing.overlay)) || (this.side && path.includes(this.side)));
  }

  /** Closes Edit layout (its editor left first; what it wrote is written). */
  closeEditLayout() {
    const editing = this.editing;
    if (!editing) return;
    this.editing = null;
    editing.stop?.();
    editing.panel.setEditing?.(false);
    editing.overlay.remove();
    this.editButton?.setAttribute('aria-pressed', 'false');
    this.barKey = null;
    this.focus?.();
  }

  // Cards across windows (ADR 0032), and the front panels' context menu.

  /** What the app told this window (`signal-window`): a card another window holds drawn as a placeholder, the card menu's targets. */
  windowState(state) {
    this.windowTold = state;
    for (const s of this.stacks.values()) this.applyHeld(s);
  }

  /** The cards another window holds, by the app's card id: where. */
  heldCards() {
    const told = this.windowTold;
    if (told?.view !== 'main') return new Map();
    return new Map((told.held ?? []).map((h) => (typeof h === 'string' ? [h, ''] : [h.card, h.where ?? ''])));
  }

  /** Stack `s`'s cards as the app names them: its front panels (named when drawn) and the cards of its open slot cards' parts (named now: a part draws its cards later). */
  namedCards(s) {
    const out = [...(s.named?.values() ?? [])].filter((c) => [...s.cards.values()].some((e) => e === c.raw || e.contains?.(c.raw)));
    for (const element of s.cards.values()) {
      // A slot's part and an include's panel (ADR 0035 §10) draw their cards later.
      if (element.localName !== 'signal-slot' && element.localName !== 'signal-include') continue;
      for (const c of cardsOf(element)) if (!out.some((o) => o.raw === c.raw)) out.push(c);
    }
    return out;
  }

  /** Stack `s`'s held cards marked (`data-held`, PANEL_CSS), each with its placeholder: where it is, Show and Bring back. */
  applyHeld(s) {
    for (const note of s.shadow?.querySelectorAll?.('.held-note') ?? []) note.remove();
    // An include's cards are in its own shadow root: the held style and notes there too.
    for (const element of s.cards.values()) {
      const root = element.localName === 'signal-include' ? element.shadowRoot : null;
      if (!root) continue;
      for (const note of root.querySelectorAll('.held-note')) note.remove();
      if (!root.querySelector('style[data-held-style]')) {
        const style = html('style', { textContent: HELD_PANEL_CSS });
        style.dataset.heldStyle = '';
        root.append(style);
      }
    }
    const held = this.heldCards();
    for (const card of this.namedCards(s)) {
      const where = held.get(card.id);
      if (where === undefined) {
        card.raw.removeAttribute?.('data-held');
        continue;
      }
      card.raw.setAttribute('data-held', '');
      const note = html('div', { className: 'held-note' });
      // Its buttons are pressed, never a drag of the Stack.
      note.addEventListener('pointerdown', (event) => event.stopPropagation());
      const show = html('button', { type: 'button', textContent: 'Show' });
      const back = html('button', { type: 'button', textContent: 'Bring back' });
      show.addEventListener('click', () => this.cardChannel?.({ type: 'window.show', card: card.id }));
      back.addEventListener('click', () => this.cardChannel?.({ type: 'card.move', card: card.id, to: 'here' }));
      note.append(html('span', { textContent: `${card.title} — in ${where || 'another window'}` }), show, back);
      card.raw.append(note);
    }
  }

  /** The card a right click at `event` is on (`{raw, id, title}`), or null: not on a control bound to a parameter (it keeps its own menu). */
  cardAt(event) {
    const path = event.composedPath?.() ?? [];
    const name = this.stackAt(event);
    const s = name ? this.stacks.get(name) : null;
    if (!s) return null;
    const cards = this.namedCards(s);
    for (const node of path) {
      if (node?.binding?.address || node?.dataset?.address) return null;
      const card = cards.find((c) => c.raw === node);
      if (card) return card;
    }
    return null;
  }

  /**
   * The plane's items in the app's context menu (`contextMenu`, as
   * ui/app/app.js asks every element on the click's path): on a front
   * panel's card at the Stack level, Edit layout, and in Signal.app the
   * card's Move to items; at the Engine, Show Chip on a chip's card; Show Instrument and Show Stack on every layer; else none.
   */
  contextMenu(event) {
    const path = event.composedPath?.() ?? [];
    if (this.editing && path.includes(this.editing.overlay)) return null;
    const level = this.level();
    const name = this.stackAt(event);
    // The Deck's empty background: a new Stack there (the owner's, 2026-11-02).
    if (!name) {
      if (level !== 'setup' && level !== 'stack') return null;
      const at = toPlane(this.view, this.point(event));
      // On another output device's box: make it the clock device (ADR 0052 phase 4).
      const device = this.model ? this.clockCandidateAt(at) : null;
      if (device) return { items: [{ id: 'make-clock', label: `Make ${device.name} the clock device` }], act: (id) => id === 'make-clock' && this.makeClock(device.key) };
      if (!this.model || path.some((node) => node?.classList?.contains?.('box') || node?.classList?.contains?.('tray'))) return null;
      return {
        items: [{ id: 'create-stack', label: 'Create new Stack' }, { id: 'import-instrument', label: 'Import Instrument…' }, { id: 'import-stack', label: 'Import Stack…' }],
        act: (id) => {
          if (id === 'create-stack') return this.addStack(at);
          if (id === 'import-instrument') return this.importInstrument();
          if (id === 'import-stack') return this.importStack();
          return false;
        },
      };
    }
    // The instrument whose front panel holds the click (on a control of it too).
    const s = this.stacks.get(name);
    // At the Engine: what the click is on (a card, a pin, a wire, inside a revealed chip too; else an instrument's or a chip's empty space).
    const hit = level === 'engine' && name === this.focused ? this.hitAt(this.point(event)) : null;
    const entry = [...(s?.cards ?? [])].find(([, element]) => path.includes(element))?.[0] ?? hit?.entry ?? null;
    const shows = [];
    // On a chip's card or anything inside it (the innermost chip under the click): Show Chip first.
    const chipId = hit?.kind === 'e-card' && hit.chipId ? hit.chipId : (hit?.chip ?? null);
    let chip = chipId ? s?.engineChips?.get(chipId) : null;
    // Else on an instrument's engine package (closed, or anything of its inside): that package, the top-level chip.
    if (!chip && hit?.entry) {
      const pkg = s?.engineChips?.get(`package ${hit.entry}`);
      const rect = this.focusRect();
      const at = rect ? toPlane(this.view, this.point(event)) : null;
      const c = pkg?.card;
      if (c && at && at.x - rect.x >= c.x && at.x - rect.x <= c.x + c.w && at.y - rect.y >= c.y && at.y - rect.y <= c.y + c.h) chip = pkg;
    }
    if (chip) shows.push({ id: 'show-chip', label: 'Show Chip' }, { id: 'separator' });
    // The Engine's own items: Add module… on empty space, Remove and Copy address on what is under the click (the edits with Edit on).
    const editing = this.engineEditing();
    const engine = [];
    if (editing && hit?.kind === 'e-space') engine.push({ id: 'add-module', label: 'Add module…' });
    if (editing && ['e-card', 'e-wire', 'e-edge'].includes(hit?.kind)) {
      const removal = removeOps(hit);
      engine.push({ id: 'remove', label: hit.kind === 'e-card' ? 'Remove' : 'Remove connection', disabled: Boolean(removal.error), ...(removal.error ? { title: removal.error } : {}) });
    }
    if (hit?.kind === 'e-card' || hit?.kind === 'e-pin') engine.push({ id: 'copy-address', label: 'Copy address' });
    if (engine.length) shows.push(...engine, { id: 'separator' });
    if (entry) shows.push({ id: 'show-instrument', label: 'Show Instrument' });
    // ADR 0051 §5: a card's instrument (the migration form) made a slot holding its engine.
    if (entry && isCardEntry(entry) && this.model && (level === 'stack' || level === 'wiring')) shows.push({ id: 'make-instrument', label: 'Make Instrument' });
    // ADR 0051 §10: a slot instrument saved as a project; one linking a project copied in.
    const slotOf = entry && !isCardEntry(entry) ? (this.graph?.top?.instances ?? []).find((i) => i.name === entry && i.slot) : null;
    if (slotOf && (level === 'stack' || level === 'wiring')) {
      if (slotOf.slot.load && !slotOf.slot.project) shows.push({ id: 'export-instrument', label: 'Save Instrument as Project…' });
      if (slotOf.slot.project) shows.push({ id: 'copy-instrument', label: 'Make Own Copy' });
    }
    shows.push({ id: 'show-stack', label: 'Show Stack' });
    if (this.model && !this.model.derived && (level === 'stack' || level === 'wiring')) shows.push({ id: 'export-stack', label: 'Save Stack as Project…' });
    // The way back of Create new Stack, and an instrument's way between Stacks (2026-12-26).
    const others = (this.model?.plane?.stacks ?? []).filter((x) => x.name !== name);
    if (!this.model?.derived && others.length && (level === 'stack' || level === 'setup')) {
      const own = this.model.plane.stacks.find((x) => x.name === name);
      if (own?.instruments.includes(entry)) for (const x of others) shows.push({ id: `to-stack ${x.name}`, label: `Move to Stack ${x.name}` });
      const full = Boolean(own?.instruments.length);
      shows.push({ id: 'remove-stack', label: 'Remove Stack', disabled: full, ...(full ? { title: 'Move its instruments to another Stack first' } : {}) });
    }
    const show = (id) => {
      if (id === 'remove-stack') return this.removeStack(name), true;
      if (id.startsWith('to-stack ')) return this.moveToStack(entry, id.slice('to-stack '.length)), true;
      if (id === 'show-chip') return this.showChip(chip), true;
      if (id === 'add-module') return this.openAddModule(hit), true;
      if (id === 'remove') return this.writeEngine(removeOps(hit)).then((ok) => ok && this.selection?.kind === 'engine' && this.selection.item.key === hit.key && this.select(null)), true;
      if (id === 'copy-address') return globalThis.navigator?.clipboard?.writeText(hit.address).catch(() => this.say('Not copied: the clipboard was refused')), true;
      if (id === 'show-instrument') return this.fitOnScreen(name, entry), true;
      if (id === 'make-instrument') return this.makeInstrument(entry), true;
      if (id === 'export-instrument') return this.exportInstrument(entry), true;
      if (id === 'copy-instrument') return this.copyInstrument(entry), true;
      if (id === 'show-stack') return this.fitOnScreen(name, null), true;
      if (id === 'export-stack') return this.exportStack(name), true;
      return false;
    };
    // The Show in items' subject (ui/app/lib/show-in.js `subjectOf`): the instance, the pin or the wire under the click.
    const subject = engineSubject(hit);
    // A control bound to a parameter, or anything with an address (a slot card's port): the app's items first (Reset to default, Copy address, Show in), then these.
    if (path.some((node) => node?.binding?.address || node?.dataset?.address)) return { withControl: true, items: shows, act: show };
    const items = [...shows];
    const card = level === 'stack' || level === 'setup' ? this.cardAt(event) : null;
    if (card && this.cardChannel) items.push({ id: 'separator' }, ...cardMenu(this.windowTold, null, card.id));
    if (level === 'stack') items.push({ id: 'separator' }, { id: 'edit-layout', label: 'Edit layout…' });
    return {
      items,
      ...(subject ? { hit: subject } : {}),
      act: (id) => {
        if (show(id)) return;
        if (id === 'edit-layout') return this.editLayout();
        const element = card?.element ?? card?.raw;
        // The window a card needs: its own size (plate px, unscaled) with the panel page's bar and margins.
        const size = { width: Math.ceil((element?.offsetWidth || 320) + 24), height: Math.ceil((element?.offsetHeight || 200) + 72) };
        const message = card ? menuMessage(id, card.id, null, size) : null;
        if (message) this.cardChannel?.(message);
      },
    };
  }

  stackAt(event) {
    for (const node of event.composedPath?.() ?? []) if (node?.dataset?.stack) return node.dataset.stack;
    return null;
  }
}
