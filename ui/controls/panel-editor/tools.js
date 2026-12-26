// Edit layout’s tools: the bar, the palette and the fields of what is selected.
// A part of the panel editor’s class (ui/controls/panel-editor.js `withParts`): `this` is the editor.

import { addCard, addControl, cardOf, describeCard, find, KINDS, makeGroup, newControl, paletteEntries, removeCard, removeCardStep, removeControl, renameCard, searchPalette, setAttributes, setScopeWide, setWide, ungroup } from '../../lib/panel-edit.js';
import { ValueEntry } from '../entry-field.js';

/** How many palette results show: the list keeps its height ("Stable layout"). */
const RESULTS = 6;

const TOOLS = `
<div class="line">
  <button type="button" class="undo" title="Undo (⌘Z): write the version before">Undo</button>
  <button type="button" class="redo" title="Redo (⇧⌘Z)">Redo</button>
  <span class="sep"></span>
  <button type="button" class="add-card">Add card</button>
  <button type="button" class="remove-card">Remove card</button>
  <button type="button" class="wide">Wide</button>
  <button type="button" class="freeze long" title="Freeze layout: write each card's place on the plate as it is laid out now (ADR 0047)">Freeze layout</button>
  <span class="sep"></span>
  <button type="button" class="group" title="Group the selected controls (Shift-click to select several)">Group</button>
  <button type="button" class="ungroup">Ungroup</button>
  <button type="button" class="remove-control long">Remove control</button>
  <span class="message" role="status"></span>
</div>
<div class="line">
  <label>Card <input class="card-title" placeholder="title" aria-label="Card title"></label>
  <label>Description <input class="card-text" placeholder="none" aria-label="Card description"></label>
</div>
<div class="line">
  <span class="address" title="The selected control's address"></span>
  <label>Label <input class="label" aria-label="Label"></label>
  <label>Taper <select class="taper" aria-label="Taper"><option value="">—</option><option>linear</option><option>log</option><option>db</option></select></label>
  <label>Min <span class="readout min" tabindex="0" role="button" aria-label="Minimum: Enter to type"></span></label>
  <label>Max <span class="readout max" tabindex="0" role="button" aria-label="Maximum: Enter to type"></span></label>
  <label>Skin <input class="skin" placeholder="none" aria-label="Skin"></label>
  <label><input type="checkbox" class="scope-wide"> wide scope</label>
</div>
<div class="line">
  <input class="search" type="text" placeholder="Add a control: search parameters and ports" aria-label="Search parameters and ports">
  <select class="kind" aria-label="Control kind"></select>
  <button type="button" class="add">Add</button>
  <span class="more"></span>
</div>
<ol class="results"></ol>`;

function* walkCards(node) {
  for (const child of node.children ?? []) {
    if (child.kind === 'card') yield child;
    yield* walkCards(child);
  }
}

export class ToolsPart {
  /** The tools' state from the selection. */
  update() {
    const t = this.tree;
    const nodes = this.selected.map((id) => find(t, id)?.node).filter(Boolean);
    const control = nodes.length === 1 && nodes[0].kind === 'control' ? nodes[0] : null;
    const group = nodes.length === 1 && nodes[0].kind === 'group' ? nodes[0] : null;
    const card = nodes.length ? cardOf(t, nodes[0].id) : null;
    const { busy, blocked, history } = this.session;
    this.$('.undo').disabled = busy || Boolean(blocked) || !history.canUndo;
    this.$('.redo').disabled = busy || Boolean(blocked) || !history.canRedo;
    const remove = this.$('.remove-card');
    remove.disabled = !card;
    remove.textContent = this.pending && this.pending === card?.id ? 'Remove card? Click again' : 'Remove card';
    // ADR 0047: on a plate a card's width is its place; Freeze only once.
    this.$('.wide').disabled = !card || Boolean(t.plate);
    this.$('.wide').setAttribute('aria-pressed', String(Boolean(card?.classes.includes('wide'))));
    this.$('.freeze').disabled = busy || Boolean(blocked) || Boolean(t.plate);
    this.$('.group').disabled = !(nodes.length > 1 && nodes.every((n) => n.kind === 'control'));
    this.$('.ungroup').disabled = !group && !(control && find(t, control.id).parent.kind === 'group');
    this.$('.remove-control').disabled = !control;
    const heading = card?.children.find((c) => c.kind === 'h2') ?? card?.children.find((c) => c.kind === 'h1');
    const field = (selector, value, enabled) => {
      const input = this.$(selector);
      if (input !== input.getRootNode().activeElement) input.value = value ?? '';
      input.disabled = !enabled;
    };
    field('.card-title', heading?.text, Boolean(card));
    field('.card-text', card?.children.find((c) => c.kind === 'p')?.text, Boolean(card));
    this.$('.address').textContent = control ? `${control.tag.replace('signal-', '')} ${control.attributes.bind ?? ''}` : '';
    field('.label', control?.attributes.label, Boolean(control));
    field('.skin', control?.attributes.skin, Boolean(control) && this.rules.controls[control.tag].includes('skin'));
    const taper = this.$('.taper');
    taper.value = control?.attributes.taper ?? '';
    taper.disabled = !control || !this.rules.controls[control.tag].includes('taper');
    const ranged = Boolean(control) && this.rules.controls[control.tag].includes('min');
    for (const end of ['min', 'max']) {
      const readout = this.$(`.readout.${end}`);
      if (!this[end]?.isOpen) readout.textContent = ranged ? (control.attributes[end] ?? '(range)') : '';
      readout.setAttribute('aria-disabled', String(!ranged));
    }
    const scope = this.$('.scope-wide');
    scope.disabled = control?.tag !== 'signal-scope';
    scope.checked = Boolean(control?.tag === 'signal-scope' && card?.classes.includes('wide'));
    this.showPalette();
  }

  say(text) {
    const message = this.$('.message');
    message.textContent = text ?? '';
    message.title = text ?? '';
  }

  // The tools.

  buildTools() {
    const tools = this.$('.tools');
    tools.innerHTML = TOOLS;
    tools.hidden = false;
    const on = (selector, type, fn) => this.$(selector).addEventListener(type, fn);
    on('.undo', 'click', () => this.step(-1));
    on('.redo', 'click', () => this.step(1));
    on('.add-card', 'click', () => {
      const card = this.selectedCard();
      const grid = card ? find(this.tree, card.id).parent : null;
      const at = card ? grid.children.indexOf(card) + 1 : Infinity;
      const result = addCard(this.tree, { cards: grid?.id ?? null, index: at, title: 'new card' });
      if (!result.error) this.selected = [result.id];
      this.apply(result);
    });
    on('.remove-card', 'click', () => {
      const card = this.selectedCard();
      if (!card) return;
      const step = removeCardStep(this.pending, this.tree, card.id);
      if (step.action === 'confirm') {
        this.pending = step.pending;
        this.say('The card holds controls: click Remove card again to remove it');
        this.update();
        return;
      }
      this.selected = [];
      this.apply(removeCard(this.tree, card.id));
    });
    on('.wide', 'click', () => {
      const card = this.selectedCard();
      if (card) this.apply(setWide(this.tree, card.id, !card.classes.includes('wide')));
    });
    on('.freeze', 'click', () => this.freeze());
    on('.group', 'click', () => {
      const result = makeGroup(this.tree, this.selected);
      if (!result.error) this.selected = [result.id];
      this.apply(result);
    });
    on('.ungroup', 'click', () => {
      const node = find(this.tree, this.selected[0]);
      const group = node?.node.kind === 'group' ? node.node : node?.parent;
      if (group?.kind === 'group') this.apply(ungroup(this.tree, group.id));
    });
    on('.remove-control', 'click', () => {
      const id = this.selected[0];
      this.selected = [];
      this.apply(removeControl(this.tree, id));
    });
    const text = (selector, op) =>
      on(selector, 'change', (event) => {
        const card = this.selectedCard();
        if (card) this.apply(op(this.tree, card.id, event.target.value.trim()));
      });
    text('.card-title', renameCard);
    text('.card-text', describeCard);
    const attribute = (selector, name) =>
      on(selector, 'change', (event) => {
        const control = this.selectedControl();
        if (control) this.apply(setAttributes(this.tree, control.id, { [name]: event.target.value.trim() || null }));
      });
    attribute('.label', 'label');
    attribute('.skin', 'skin');
    attribute('.taper', 'taper');
    on('.scope-wide', 'change', (event) => {
      const control = this.selectedControl();
      if (control) this.apply(setScopeWide(this.tree, control.id, event.target.checked));
    });
    // Min and max: M2.9-4's value entry, in the parameter's unit and range.
    for (const end of ['min', 'max']) {
      const readout = this.$(`.readout.${end}`);
      this[end] = new ValueEntry(readout, {
        enabled: () => this.selectedControl() && readout.getAttribute('aria-disabled') !== 'true',
        spec: () => this.rangeSpec(),
        value: () => {
          const spec = this.rangeSpec();
          const written = Number(this.selectedControl()?.attributes[end]);
          return Number.isFinite(written) ? written : spec.range[end];
        },
        apply: (value) => {
          const control = this.selectedControl();
          if (control) this.apply(setAttributes(this.tree, control.id, { [end]: String(value) }));
        },
        note: (text) => this.say(text),
        closed: () => this.update(),
        focus: () => readout.focus(),
      });
      readout.addEventListener('click', () => this[end].open());
      readout.addEventListener('keydown', (event) => {
        if (event.key === 'Enter' && !this[end].isOpen) {
          event.preventDefault();
          this[end].open();
        }
      });
    }
    on('.search', 'input', () => {
      this.picked = [];
      this.showPalette();
    });
    on('.kind', 'change', () => this.showPalette());
    on('.add', 'click', () => this.add());
    this.$('.results').replaceChildren(
      ...Array.from({ length: RESULTS }, () => {
        const item = document.createElement('li');
        const button = document.createElement('button');
        button.type = 'button';
        button.addEventListener('click', () => this.pick(button.entry));
        item.append(button);
        return item;
      }),
    );
  }

  /** The selected control's parameter, for its min and max (`parseValue`'s spec). */
  rangeSpec() {
    const control = this.selectedControl();
    const written = (control?.attributes.bind ?? '').split(/[\s,]+/)[0];
    // ADR 0046: a part's relative address, rooted.
    const address = this.panel.absoluteAddress?.(written) ?? written;
    const parameter = (this.connection.description?.controls ?? []).find((c) => c.address === address) ??
      paletteEntries(this.connection.description).find((e) => e.address === address) ?? {};
    return {
      unit: parameter.unit ?? null,
      range: { min: parameter.min ?? -Infinity, max: parameter.max ?? Infinity },
      taper: control?.attributes.taper ?? 'linear',
      kind: null,
    };
  }

  selectedControl() {
    const node = find(this.tree, this.selected[0])?.node;
    return this.selected.length === 1 && node?.kind === 'control' ? node : null;
  }

  selectedCard() {
    return this.selected.length ? cardOf(this.tree, this.selected[0]) : null;
  }

  // The palette.

  /** The palette's entries: a part's are its slot's addresses, relative (ADR 0046). */
  palette() {
    const entries = paletteEntries(this.connection.description);
    return this.panel.paletteEntries?.(entries) ?? entries;
  }

  showPalette() {
    const entries = this.palette();
    const { shown, more } = searchPalette(entries, this.$('.search').value, RESULTS);
    for (const [i, item] of [...this.$('.results').children].entries()) {
      const button = item.firstChild;
      const entry = shown[i] ?? null;
      button.entry = entry;
      button.textContent = entry ? `${entry.address}  ${entry.kinds.join(' ') || '(no kind)'}` : '';
      button.title = entry ? `${entry.address} (${entry.what})` : '';
      button.style.visibility = entry ? 'visible' : 'hidden';
      button.setAttribute('aria-pressed', String(Boolean(entry && this.picked.some((p) => p.address === entry.address))));
    }
    this.$('.more').textContent = more ? `${more} more: narrow the search` : '';
    const kinds = this.picked[0]?.kinds ?? [];
    const select = this.$('.kind');
    const wanted = kinds.join(' ');
    if (select.dataset.kinds !== wanted) {
      select.dataset.kinds = wanted;
      select.replaceChildren(...kinds.map((k) => Object.assign(document.createElement('option'), { value: k, textContent: k === 'xy' ? '2D input' : k })));
    }
    const kind = select.value;
    this.$('.add').disabled = !kinds.length || (kind === 'xy' && this.picked.length < 2);
  }

  /** A palette result clicked: picked (a second one for a 2D input's y). */
  pick(entry) {
    if (!entry) return;
    const xy = this.$('.kind').value === 'xy';
    if (xy && this.picked.length === 1 && this.picked[0].address !== entry.address) this.picked = [this.picked[0], entry];
    else this.picked = [entry];
    this.say(xy && this.picked.length === 1 ? 'A 2D input: pick its y parameter too' : '');
    this.showPalette();
  }

  add() {
    const kind = this.$('.kind').value;
    if (!KINDS[kind]) return;
    const spec = newControl(kind, this.picked, this.connection.description);
    if (spec.error) {
      this.say(spec.error);
      return;
    }
    let tree = this.tree;
    let into = this.selectedControl() ? find(tree, this.selected[0]).parent.id : this.selectedCard()?.id;
    let index = this.selectedControl() ? find(tree, this.selected[0]).index + 1 : Infinity;
    if (!into) {
      // Into the last card, made when there is none.
      const cards = [...walkCards(tree)];
      if (cards.length) into = cards[cards.length - 1].id;
      else {
        const made = addCard(tree, { title: 'new card' });
        tree = made.tree;
        into = made.id;
      }
      index = Infinity;
    }
    if (find(tree, into)?.node.kind === 'card' && this.selectedControl() && find(tree, this.selected[0]).parent.kind === 'card') index = Infinity;
    const result = addControl(tree, spec, { into, index });
    if (!result.error) this.selected = [result.id];
    this.picked = [];
    this.apply(result);
  }
}
