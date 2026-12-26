// The sidebar: what is selected, its connections and parameters.
// A part of <signal-schematic>’s class (ui/controls/schematic.js `withParts`): `this` is the schematic.

import { ValueEntry } from '../entry-field.js';
import { removeConnection } from '../../lib/schematic-patch.js';
import { addressesText, LEGEND, SELECT_HELP, sidebar } from '../../lib/schematic-sidebar.js';
import { moduleInfo, projectKey } from '../../lib/schematic-palette.js';
import { hitKey, toggled, traceTarget } from '../../lib/schematic-select.js';
import { formatFixed } from '../../lib/format.js';
import { aroundReason, editLevel } from '../../lib/schematic-open.js';
import { breadcrumbs } from '../../lib/schematic-scene.js';
import { cardStream, dragMessage, releaseMessage, resetMessage, rowValues } from '../../lib/schematic-inspector.js';
import { isDiscrete, selectOptions, selectValue, valueLabel } from '../../lib/value-set.js';
import { el, html, MAC } from './shared.js';

/** Where the sidebar's collapse is kept, per viewer (localStorage). */
const SIDE_KEY = 'signal.schematic.sidebar';

export class SidePart {
  // The sidebar.

  buildSide() {
    this.side = html('aside', { className: 'side' });
    this.side.setAttribute('aria-label', 'Selection');
    const head = html('div', { className: 'side-head' });
    this.collapseButton = html('button', { type: 'button', className: 'collapse' });
    this.collapseButton.addEventListener('click', () => {
      this.setCollapsed(!this.hasAttribute('side-collapsed'));
      this.focus({ preventScroll: true });
    });
    this.sideTitle = html('h2', { textContent: 'Selection' });
    head.append(this.collapseButton, this.sideTitle);
    this.sideBody = html('div', { className: 'side-body' });
    this.side.append(head, this.sideBody);
    let collapsed = false;
    try {
      collapsed = globalThis.localStorage?.getItem(SIDE_KEY) === 'collapsed';
    } catch {
      // No storage here (a private window, blocked site data): open.
    }
    this.setCollapsed(collapsed, false);
    return this.side;
  }

  /** The sidebar collapsed to a thin strip, or open; kept for this viewer when `keep`. */
  setCollapsed(collapsed, keep = true) {
    // In the Deck the floating inspector's ‹ closes it.
    if (this.hasAttribute('plane') && collapsed && this.hasAttribute('inspecting')) {
      this.removeAttribute('inspecting');
      return;
    }
    this.toggleAttribute('side-collapsed', collapsed);
    this.collapseButton.textContent = collapsed ? '›' : '‹';
    this.collapseButton.title = collapsed ? 'Show the sidebar' : 'Hide the sidebar';
    this.collapseButton.setAttribute('aria-expanded', String(!collapsed));
    if (!keep) return;
    try {
      globalThis.localStorage?.setItem(SIDE_KEY, collapsed ? 'collapsed' : 'open');
    } catch {
      // Not kept: it opens next time.
    }
  }

  /** The sidebar shown (opened if collapsed) and scrolled to its top: the menu's Inspect. */
  revealSide() {
    if (this.hasAttribute('plane')) this.setAttribute('inspecting', '');
    if (this.hasAttribute('side-collapsed')) this.setCollapsed(false);
    this.sideBody.scrollTop = 0;
  }

  /** What the sidebar's buttons depend on besides the selection: a selected composite open (its Open in place or Close). */
  sideStateKey() {
    if (!this.drawn) return '';
    // The level edited (M2.13-3): a part around it has its edits off, so its buttons follow it opening and closing.
    const edited = this.selected.length ? editLevel(this.drawn).path : '';
    const s = this.selected.length === 1 ? this.selected[0] : null;
    if (s?.kind !== 'instance' || !s.node.composite) return edited;
    return `${edited} ${this.drawn.open.has(s.address)}`;
  }

  /**
   * A `modules` reply (the Add module browser's, or the sidebar's own request):
   * what each type is, for the sidebar's description and group.
   */
  modulesSeen(modules) {
    this.modulesKnown = { info: moduleInfo(modules), project: projectKey(this.graph), asking: null };
    if (this.selected.length === 1 && this.selected[0].kind === 'instance') this.showSide();
  }

  /**
   * The types' descriptions for the sidebar: asked for once per project
   * when a primitive is selected (ADR 0027 §6: a native primitive shows its
   * formula when selected); null until known.
   */
  typeInfo() {
    const known = this.modulesKnown;
    const project = projectKey(this.graph);
    if (known.info && known.project === project) return known.info;
    const want = this.selected.length === 1 && this.selected[0].kind === 'instance' && !this.selected[0].node.composite;
    if (want && known.asking !== project && this.connection?.request) {
      known.asking = project;
      this.connection.request({ type: 'modules' }).then(
        (modules) => {
          if (projectKey(this.graph) === project) this.modulesSeen(modules);
        },
        () => {
          if (this.modulesKnown === known) known.asking = null;
        },
      );
    }
    return known.project === project ? known.info : null;
  }

  /** The sidebar's model of the selection now (ui/lib/schematic-sidebar.js). */
  sideModel() {
    const drawn = this.drawn;
    const crumb = drawn ? breadcrumbs(drawn).at(-1) : { path: '', level: '' };
    return sidebar(this.selected, {
      graph: this.graph,
      description: this.connection?.description,
      types: this.typeInfo(),
      layoutOf: (level) => this.layoutOf(level),
      editing: this.editor.editing,
      shown: { path: crumb.path, level: crumb.level },
      menu: (hit) => (drawn ? this.menuContext(hit, { x: this.viewport.w / 2, y: this.viewport.h / 2 }) : {}),
    });
  }

  /**
   * The sidebar built again for the selection. Its width never changes,
   * whatever it shows; its scroll is kept while it shows the same parts.
   */
  showSide() {
    if (!this.sideBody) return;
    this.stopCardStream();
    const model = this.sideModel();
    this.cardModel = model;
    this.cardRows = [];
    this.sideMeter = null;
    this.sideShownKey = this.sideStateKey();
    const key = this.selected.map(hitKey).join('\n');
    // A Trace section's link keeps the sidebar where it is (the person walks down its tree).
    const scroll = key === this.sideKey || this.keepSideScroll ? this.sideBody.scrollTop : 0;
    this.keepSideScroll = false;
    this.sideKey = key;
    this.sideTitle.textContent = model.kind === 'project' ? 'Project' : model.kind === 'control' ? 'Panel control' : model.kind === 'group' ? (model.pinGroup ? 'Pin group' : 'Selection') : model.kind === 'port' ? 'Pin' : model.kind === 'wire' ? 'Connection' : 'Instance';
    const parts = [...this.traceParts(), html('h3', { textContent: model.title, title: model.title }), html('div', { className: 'subtitle', textContent: model.subtitle })];
    // What a primitive's type is: its rustdoc summary with its formula (ADR 0027 §6).
    if (model.about) parts.push(html('p', { className: 'about', textContent: model.about }));
    if (model.actions?.length) parts.push(this.actionButtons(model.actions));
    if (model.fields.length) {
      const list = html('dl');
      for (const [label, value] of model.fields) list.append(html('dt', { textContent: label }), html('dd', { textContent: value }));
      parts.push(list);
    }
    if (model.kind === 'project') parts.push(...this.legendParts());
    if (model.kind === 'instance') parts.push(...this.pinParts(model));
    if (model.kind === 'wire') parts.push(...this.wireParts(model));
    if (model.kind === 'port') parts.push(...this.portParts(model));
    if (model.kind === 'group') parts.push(...this.groupParts(model));
    if (model.kind === 'control') parts.push(...this.controlParts(model));
    if (model.parameters?.length) {
      parts.push(html('h4', { textContent: model.kind === 'control' ? 'Value' : model.editable ? 'Parameters' : 'Parameters (set in the composite’s file)' }));
      for (const row of model.parameters) parts.push(this.parameterRow(row));
    }
    if (this.selected.length === 1) parts.push(...this.editor.cardParts(this.selected[0]));
    this.sideBody.replaceChildren(...parts);
    this.sideBody.scrollTop = scroll;
    this.refreshCard();
    this.updateCardStream();
    this.applyBars();
  }

  /** The actions' buttons: menu items (`{id, label, disabled, title}`), done on the selection. */
  actionButtons(actions) {
    const row = html('div', { className: 'actions' });
    for (const action of actions) {
      const button = html('button', { type: 'button', textContent: action.label, disabled: Boolean(action.disabled) });
      if (action.title) button.title = action.title;
      button.addEventListener('click', () => this.sideAct(action.id));
      row.append(button);
    }
    return row;
  }

  /** Action `id` of the sidebar, on the selection. */
  sideAct(id) {
    const selected = this.selected;
    this.focus({ preventScroll: true });
    if (id === 'delete-all') this.deleteSelection();
    else if (id === 'copy-addresses') this.copy(addressesText(selected));
    else if (id === 'trace' && selected.length > 1) this.startTrace(traceTarget(selected));
    else if (selected.length === 1) this.menuAct(id, { hit: selected[0], point: { x: this.viewport.w / 2, y: this.viewport.h / 2 } });
    // What the action changed (Open in place, Close) shows at the next frame's check; the rest now.
    this.schedule();
  }

  /** A link that selects `hit` (Shift or ⌘: adds it or takes it out), or plain text when there is nothing to select. */
  link(label, hit) {
    const button = html('button', { type: 'button', className: 'link', textContent: label, disabled: !hit });
    if (hit) {
      button.title = `Select ${label}`;
      button.addEventListener('click', (event) => {
        this.focus({ preventScroll: true });
        this.select(event.shiftKey || event.metaKey || (!MAC && event.ctrlKey) ? toggled(this.selected, hit) : [hit]);
      });
    }
    return button;
  }

  legendParts() {
    const list = html('div', { className: 'legend' });
    for (const entry of LEGEND) {
      const swatch = el('svg', { viewBox: '0 0 28 10', 'aria-hidden': 'true' });
      if (entry.swatch.startsWith('wire')) swatch.append(el('path', { class: entry.swatch, d: 'M1 5 C 10 5, 18 5, 27 5' }));
      else swatch.append(el('circle', { class: entry.swatch, cx: 14, cy: 5, r: 3.5 }));
      list.append(swatch, html('span', { textContent: entry.label }));
    }
    return [html('h4', { textContent: 'Legend' }), list, html('div', { className: 'subtitle', textContent: SELECT_HELP })];
  }

  /** A connection's line: the wire (a link), its other end (a link), and in Edit patch its removal. */
  connectionItem(c, level) {
    const item = html('li');
    const what = html('span');
    // In the signal's direction: an output's wire, then the pin it reaches
    // (`→ wire /echo.in`); an input's source, then its wire (`/melody.hz wire →`).
    const out = c.wire.label.startsWith('→');
    const wire = this.link(out ? '→ wire' : 'wire →', c.wire.hit);
    wire.title = `Select the wire ${c.wire.hit.from} → ${c.wire.hit.to}`;
    const end = this.link(c.end.label, c.end.hit);
    if (out) what.append(wire, ' ', end);
    else what.append(end, ' ', wire);
    item.append(what);
    if (this.editor.editing && c.removable) {
      // Around the innermost open composite (M2.13-3): shown, off, its title saying why.
      const around = this.drawn && level !== editLevel(this.drawn).level ? aroundReason(this.drawn, c.wire.hit) : null;
      const remove = html('button', { type: 'button', className: 'remove', textContent: '×', title: around ?? 'Remove this connection', disabled: Boolean(around) });
      remove.addEventListener('click', () => {
        this.focus({ preventScroll: true });
        const { from, to } = c.wire.hit.wire.written;
        this.editor.write(0, level, [removeConnection(from, to)]);
      });
      item.append(remove);
    } else item.append(html('span'));
    return item;
  }

  pinParts(model) {
    const parts = [html('h4', { textContent: 'Pins' })];
    for (const pin of model.pins) {
      const row = html('div', { className: 'pinrow' });
      const dot = html('span', { className: ['dot', pin.shape, pin.connected ? 'connected' : ''].filter(Boolean).join(' ') });
      const what = html('span', { className: 'what', textContent: [pin.role === 'parameter' ? 'param' : pin.direction, pin.kind, pin.rate == null ? null : `÷${pin.rate}`].filter(Boolean).join(' · ') });
      row.append(dot, this.link(pin.name, pin.hit), what);
      parts.push(row);
      if (pin.connections.length) {
        const wires = html('ul', { className: 'wires' });
        for (const c of pin.connections) wires.append(this.connectionItem(c, pin.hit.level));
        parts.push(wires);
      }
    }
    return parts;
  }

  wireParts(model) {
    const list = html('dl');
    for (const end of model.links) {
      const dd = html('dd');
      dd.append(this.link(end.label, end.hit));
      list.append(html('dt', { textContent: end.name }), dd);
    }
    return [html('h4', { textContent: 'Ends' }), list];
  }

  portParts(model) {
    const parts = [];
    if (model.meter) {
      // Fixed size whatever its state: only the fill's scale and the word change.
      const row = html('div', { className: 'meter-row' });
      const track = html('div', { className: 'meter-track' });
      const fill = html('div', { className: 'meter-fill' });
      track.append(fill);
      const state = html('span', { className: 'meter-state' });
      row.append(track, state);
      this.sideMeter = { address: this.selected[0].address, fill, state, shown: null };
      parts.push(html('h4', { textContent: 'Level' }), row);
    }
    parts.push(html('h4', { textContent: `Connections (${model.connections.length})` }));
    if (model.connections.length) {
      const list = html('ul', { className: 'wires' });
      for (const c of model.connections) list.append(this.connectionItem(c, this.selected[0].level));
      parts.push(list);
    } else parts.push(html('div', { className: 'subtitle', textContent: 'none' }));
    // A boundary pin's other side (2026-10-20): each a link that goes there (into the composite, or back out).
    const across = model.across;
    if (across) {
      parts.push(html('h4', { textContent: `${across.title} (${across.items.length})` }));
      if (across.items.length) {
        const list = html('ul', { className: 'wires across' });
        for (const item of across.items) {
          const li = html('li');
          li.append(this.revealLink(item.label, item.reveal));
          list.append(li);
        }
        parts.push(list);
      } else parts.push(html('div', { className: 'subtitle', textContent: across.empty }));
    }
    return parts;
  }

  /** A panel control's binds (links to the pins), the wires drawn into its input, and its properties' fields. */
  controlParts(model) {
    const parts = [html('h4', { textContent: 'Binds' })];
    const list = html('ul', { className: 'wires' });
    for (const bind of model.binds) {
      const item = html('li');
      const what = html('span');
      what.append(`${bind.role} `, this.link(bind.label, bind.hit));
      item.append(what, html('span'));
      list.append(item);
    }
    parts.push(list);
    // A control that sets something: what else drives it, drawn into its input (an automated fader's).
    if (model.binds.some((b) => b.role === 'sets')) {
      parts.push(html('h4', { textContent: `Into its input (${model.connections.length})` }));
      if (model.connections.length) {
        const wires = html('ul', { className: 'wires' });
        for (const c of model.connections) wires.append(this.connectionItem(c, this.selected[0].level));
        parts.push(wires);
      } else parts.push(html('div', { className: 'subtitle', textContent: 'nothing: the control alone sets it' }));
    }
    const node = this.selected[0]?.node;
    if (node?.kind === 'control') parts.push(...this.controlProperties.parts(node));
    return parts;
  }

  groupParts(model) {
    const parts = model.notes.map((text) => html('div', { className: 'note', textContent: text }));
    parts.push(html('h4', { textContent: 'Members' }));
    const list = html('ul');
    for (const member of model.members) {
      const item = html('li');
      item.append(this.link(member.label, member.hit));
      list.append(item);
    }
    if (model.more) list.append(html('li', { className: 'subtitle', textContent: `and ${model.more} more` }));
    parts.push(list);
    if (model.counts.instance) parts.push(html('div', { className: 'subtitle', textContent: 'Drag one of the boxes to move those of its level together.' }));
    return parts;
  }

  parameterRow(row) {
    const box = html('div', { className: 'row' });
    const name = html('span', { textContent: row.name, title: row.address });
    const base = html('span', { className: 'readout', title: 'base' });
    const effective = html('span', { className: 'readout', title: 'effective' });
    const mark = html('span', { className: 'mark', textContent: '•', title: 'unsaved' });
    box.append(name, base, effective, mark);
    const shown = { row, base, effective, mark, input: null };
    if (row.editable) {
      // ADR 0043: a discrete parameter is a selector of its named values.
      const input = isDiscrete(row) ? html('select', {}) : html('input', { type: 'range', min: row.min, max: row.max, step: (row.max - row.min) / 1000 || 'any' });
      // ADR 0034: every control has a name a screen reader says.
      input.setAttribute('aria-label', row.name);
      if (isDiscrete(row)) for (const option of selectOptions(row.values)) input.append(html('option', { value: option.value, textContent: option.label, title: option.title }));
      input.dataset.address = row.address;
      input.dataset.label = row.name;
      input.addEventListener('input', () => this.send(dragMessage(row.address, Number(input.value))));
      input.addEventListener('change', () => this.send(releaseMessage(row.address, Number(input.value))));
      input.addEventListener('dblclick', () => this.send(resetMessage(row.address)));
      // A typed value (docs/ui-controls.md "Value entry"): a double-click on
      // the base, or Enter on the slider; sent as a release is, the clamp's
      // reason on the message line.
      shown.entry = new ValueEntry(base, {
        spec: () => ({ unit: row.unit, range: { min: row.min, max: row.max }, taper: row.taper, kind: row.kind }),
        value: () => shown.value,
        apply: (value) => {
          shown.value = value;
          input.value = isDiscrete(row) ? selectValue(row.values, value, row.snap) : String(value);
          this.send(dragMessage(row.address, value));
          this.send(releaseMessage(row.address, value));
        },
        note: (text) => {
          if (text) this.say(text);
          else if (this.message.textContent === shown.notice) this.say('');
          shown.notice = text;
        },
        closed: () => this.refreshCard(),
        focus: () => input.focus({ preventScroll: true }),
      });
      input.addEventListener('keydown', (event) => {
        if (event.key === 'Enter' && shown.entry.open()) event.preventDefault();
      });
      box.append(input);
      shown.input = input;
    }
    this.cardRows.push(shown);
    return box;
  }

  send(message) {
    this.connection?.request?.(message).catch((error) => this.say(error.message));
  }

  /** The card's values, in place: same boxes, same widths; the panel controls' with them. */
  refreshCard() {
    this.updateControls();
    for (const shown of this.cardRows) {
      const values = rowValues(shown.row, this.cardValues, this.connection?.unsaved, this.connection?.description);
      shown.value = values.base;
      const text = (v) => (isDiscrete(shown.row) ? valueLabel(shown.row.values, v, shown.row.snap) : formatFixed(v, shown.row.unit));
      if (!shown.entry?.isOpen) shown.base.textContent = text(values.base);
      shown.effective.textContent = text(values.effective);
      shown.mark.classList.toggle('on', Boolean(values.unsaved));
      if (shown.input && document.activeElement !== shown.input && this.shadowRoot.activeElement !== shown.input && Number.isFinite(values.base)) {
        shown.input.value = isDiscrete(shown.row) ? selectValue(shown.row.values, values.base, shown.row.snap) : String(values.base);
      }
    }
  }

  updateCardStream() {
    const stream = this.active ? cardStream(this.cardModel) : null;
    const key = stream ? JSON.stringify(stream) : null;
    if (key === this.cardKey) return;
    this.stopCardStream();
    if (!stream || !this.connection) return;
    this.cardKey = key;
    this.cardStop = this.connection.subscribe(stream, (frame) => {
      stream.addresses.forEach((address, i) => {
        const v = frame.values?.[i];
        if (v) this.cardValues.set(address, v);
      });
      this.refreshCard();
    });
  }

  stopCardStream() {
    this.cardStop?.();
    this.cardStop = null;
    this.cardKey = null;
    this.cardValues.clear();
  }
}
