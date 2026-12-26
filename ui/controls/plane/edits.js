// The plane’s choosers and its writes: `patch` (with undo and redo) and `panel.write` through the existing paths.
// A part of <signal-plane>’s class (ui/controls/plane.js `withParts`): `this` is the plane.

import { loadWhitelist } from '../panel-editor.js';
import { parseContent, serialize } from '../../lib/panel-tree.js';
import { setAttributes } from '../../lib/panel-edit.js';
import { graphGeneration, named } from '../../lib/opening.js';
import { instrumentTitle } from '../../lib/plane-instruments.js';
import { portIndex } from '../../lib/plane-wiring.js';
import { engineOf } from '../../lib/plane-control.js';
import { norm, removeOps } from '../../lib/plane-engine-edit.js';
import { addConnection, connectTargets, removeConnection } from '../../lib/schematic-patch.js';
import { controlNode, html } from './shared.js';

export class EditsPart {
  // Choosers: a small list at the pointer, one patch on a pick.

  chooseInput(from, entry, at, pick = (a) => this.writePatch([addConnection(from, a)], `${from} → ${a}`)) {
    const level = this.graph?.top;
    const names = new Set(engineOf(entry, this.model.owner));
    const shape = portIndex(level?.instances ?? []).get(from)?.port?.shape ?? 'signal';
    const [instance, port] = String(from).replace(/^\//, '').split('.');
    const targets = connectTargets(level, { instance, port, shape }).filter((t) => names.has(t.instance));
    this.openChooser(`Connect ${from} to ${instrumentTitle(entry, this.cards)}:`, targets.map((t) => ({ text: `${t.instance}.${t.port}${t.parameter ? ' (parameter)' : ''}`, act: () => pick(`/${t.instance}.${t.port}`) })), at);
  }

  /**
   * A Wiring cable from `source` (a port) dropped outside the instruments: a list of what lies outside the focused Stack
   * and fits, the outputs (audio_out sinks, other Stacks, unstacked instances), each pick one connection (one undo).
   */
  chooseOutside(source, at) {
    const level = this.graph?.top;
    const outside = (name) => this.model?.stackOf?.get(name) !== this.focused;
    const [instance, port] = String(source.address).replace(/^\//, '').split('.');
    if (source.side === 'out') {
      const shape = portIndex(level?.instances ?? []).get(source.address)?.port?.shape ?? 'signal';
      const targets = connectTargets(level, { instance, port, shape }).filter((t) => outside(t.instance) && !t.parameter);
      return this.openChooser(`Connect ${source.address} outside the Stack to:`, targets.map((t) => ({ text: `${t.instance}.${t.port}`, act: () => this.writePatch([addConnection(source.address, `/${t.instance}.${t.port}`)], `${source.address} → /${t.instance}.${t.port}`) })), at);
    }
    const wanted = portIndex(level?.instances ?? []).get(source.address)?.port?.shape ?? 'signal';
    const shapeOf = (shape) => (shape && typeof shape === 'object' ? 'vector' : shape);
    const outs = (level?.instances ?? []).filter((i) => outside(i.name)).flatMap((i) => (i.ports ?? []).filter((p) => p.direction === 'out' && shapeOf(p.shape) === shapeOf(wanted)).map((p) => p.address));
    return this.openChooser(`Into ${source.address} from outside the Stack:`, outs.map((a) => ({ text: a.replace(/^\//, ''), act: () => this.writePatch([addConnection(a, source.address)], `${a} → ${source.address}`) })), at);
  }

  chooseOutput(entry, at, pick, into = '') {
    const names = new Set(engineOf(entry, this.model.owner));
    const outs = [];
    // Only outputs of the target's shape (a parameter takes a signal).
    const wanted = portIndex(this.graph?.top?.instances ?? []).get(into)?.port?.shape ?? 'signal';
    const shapeOf = (shape) => (shape && typeof shape === 'object' ? 'vector' : shape);
    for (const i of this.graph?.top?.instances ?? []) {
      if (!names.has(i.name)) continue;
      for (const p of i.ports ?? []) if (p.direction === 'out' && p.address !== into && (!into || shapeOf(p.shape) === shapeOf(wanted))) outs.push(p.address);
    }
    this.openChooser(`From ${instrumentTitle(entry, this.cards)}’s outputs${into ? ` into ${into}` : ''}:`, outs.map((a) => ({ text: a.replace(/^\//, ''), act: () => pick(a) })), at);
  }

  chooseParameter(control, at) {
    const names = new Set(engineOf(this.opened, this.model.owner));
    const list = [];
    for (const i of this.graph?.top?.instances ?? []) if (names.has(i.name)) for (const p of i.parameters ?? []) list.push(p.address);
    this.openChooser(`Bind ${control.label || control.tag} to:`, list.map((a) => ({ text: a.replace(/^\//, ''), act: () => this.rebind(control, a) })), at);
  }

  openChooser(title, options, at) {
    this.closeChooser();
    if (!options.length) return this.say(`${title} nothing fits`);
    const list = html('div', { className: 'chooser', role: 'menu' });
    list.append(html('div', { className: 'chooser-title', textContent: title }));
    for (const o of options.slice(0, 200)) {
      const b = html('button', { type: 'button', textContent: o.text, role: 'menuitem' });
      b.addEventListener('click', () => {
        this.closeChooser();
        o.act();
      });
      list.append(b);
    }
    this.chooser = list;
    this.stage.append(list);
    // Inside the stage: it never scrolls, it stands where it fits.
    const w = list.offsetWidth;
    const h = list.offsetHeight;
    list.style.left = `${Math.max(8, Math.min(at.x, this.viewport.w - w - 8))}px`;
    list.style.top = `${Math.max(8, Math.min(at.y, this.viewport.h - h - 8))}px`;
    list.querySelector('button')?.focus();
  }

  closeChooser() {
    this.chooser?.remove();
    this.chooser = null;
  }

  // Edits: `patch` (connections) and `panel.write` (binds), through the existing paths; undo and redo for the patches.

  writePatch(ops, what, step = 0, level = '') {
    const asked = step === 0 ? this.session.request(level, ops) : step < 0 ? this.session.undo() : this.session.redo();
    if (!asked) return Promise.resolve(false);
    if (asked.refused) {
      this.say(asked.refused);
      return Promise.resolve(false);
    }
    const request = this.connection?.request?.(asked.message);
    if (!request) {
      this.session.refused({ message: 'Not connected' }, asked.pending);
      this.say('Not written: not connected');
      return Promise.resolve(false);
    }
    return request.then(
      (reply) => {
        this.session.written(reply, asked.pending);
        this.say(step < 0 ? 'Undone' : step > 0 ? 'Redone' : `Written: ${what} (${this.levelFile(level)})`);
        return true;
      },
      (error) => {
        const result = this.session.refused(error, asked.pending);
        this.say(result.cleared ?? `Not written: ${result.reason}`);
        return false;
      },
    );
  }

  /** Control `control` bound to `address` instead of `was` (`panel.write` of the panel with that one attribute changed). */
  async rebind(control, address, was = control.binds.length === 1 ? control.binds[0] : null) {
    // A control of several addresses (a 2D input's x and y) keeps the others: only the leg moved (`was`) changes.
    const nth = control.binds.findIndex((b) => norm(b) === norm(was));
    if (nth < 0) return this.say(`Not bound: ${control.label || control.tag} drives ${control.binds.length} parameters; move the one leg you mean at the Engine, with Edit on`);
    if (control.binds[nth] === address) return;
    const bind = control.binds.map((b, i) => (i === nth ? address : b)).join(' ');
    try {
      const generation = graphGeneration(this.graph);
      const rules = this.rules ?? (await loadWhitelist());
      const read = await this.request({ type: 'panel.read', file: 'main.html' });
      if (!read.exists) return this.say('Not bound: the project has no panel file');
      if (!read.editable) return this.say(`Not bound: ${read.reason ?? 'the panel is not editable'}`);
      const parsed = parseContent(read.html, rules, { mode: 'read' });
      if (parsed.error) return this.say(`Not bound: the panel is not one the editor writes (${parsed.error})`);
      const node = controlNode(parsed.tree, this.cards, this.opened, control);
      if (!node) return this.say('Not bound: the control is no longer in the panel');
      const changed = setAttributes(parsed.tree, node.id, { bind });
      if (changed.error) return this.say(`Not bound: ${changed.error}`);
      await this.request(named({ type: 'panel.write', file: 'main.html', html: serialize(changed.tree, rules), plate: read.plate ?? null, base: read.base }, generation));
      this.say(`${control.label || control.tag} now binds ${address} (ui/main.html)`);
      this.readPanel();
    } catch (error) {
      this.say(`Not bound: ${error.message}`);
    }
  }

  /** The selected cable or automation removed (`patch`); a leg, a port or an edge pin is not removed here. */
  deleteSelection() {
    const sel = this.selection;
    if (!sel) return false;
    if (sel.kind === 'engine') {
      if (!this.engineEditing()) return false;
      this.writeEngine(removeOps(sel.item, this.graph?.composites?.[sel.item?.patchLevel])).then((ok) => ok && this.select(null));
      return true;
    }
    if (sel.kind === 'cable') {
      if (sel.edge) {
        this.say('A cable through the Stack’s edge is the Setup level’s: remove it there');
        return true;
      }
      this.writePatch([removeConnection(sel.from, sel.to)], `${sel.from} → ${sel.to} removed`).then((ok) => ok && this.select(null));
      return true;
    }
    if (sel.kind === 'auto') {
      if (!sel.to) {
        this.say('Select an automation wire to remove it');
        return true;
      }
      if (sel.inner) {
        this.say(`${sel.from} → ${sel.to} is inside ${sel.level}: edit it in its Engine`);
        return true;
      }
      this.writePatch([removeConnection(sel.from, sel.to)], `${sel.from} → ${sel.to} removed`).then((ok) => ok && this.select(null));
      return true;
    }
    return false;
  }
}
