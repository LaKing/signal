// The context menu, and what it and the keys do to the selection.
// A part of <signal-schematic>’s class (ui/controls/schematic.js `withParts`): `this` is the schematic.

import { graphGeneration, named } from '../../lib/opening.js';
import { menusClaimed } from '../context-menu.js';
import { paletteLevel } from '../../lib/schematic-patch.js';
import { disconnectOps, schematicMenu } from '../../lib/schematic-menu.js';
import { tooLargeText } from '../../lib/schematic-sidebar.js';
import { allOf, deletePlan, groupControls, has } from '../../lib/schematic-select.js';
import { insideKey, resetInverse } from '../../lib/schematic-layout.js';
import { isPreviewLevel, isSlotInside, levelData } from '../../lib/slot.js';
import { aroundReason, editLevel, shownFrame } from '../../lib/schematic-open.js';
import { breadcrumbs } from '../../lib/schematic-scene.js';
import { portHit } from '../../lib/schematic-hit.js';
import { pan, toScreen } from '../../lib/schematic-view.js';
import { html } from './shared.js';

export class MenuPart {
  // The context menu.

  /**
   * The menu of what `event` (a right click, or the keyboard's) is over:
   * `{items, act(id), closed()}` (`schematicMenu`'s items), or null outside
   * the drawing (the bar, the sidebar, a field), whose right clicks are not
   * the schematic's. Signal.app's menu shows the items first; in a browser
   * this element's own does (`ownMenu`). `close()` closes whichever shows
   * them: called when its target goes with a pushed `graph`, and on a
   * scroll or a zoom. Until it closes the target is marked as hovered.
   */
  contextMenu(event, close = null) {
    if (!this.drawn) return null;
    const origin = event.composedPath?.()[0];
    // The keyboard's (`keyboardMenu`), or the system's on the focused element.
    const anchored = this.keyMenu ?? (origin === this ? this.menuAnchor() : null);
    if (!anchored && origin !== this.svg && !this.svg.contains(origin)) return null;
    const point = anchored ? anchored.point : this.point(event);
    const target = { hit: anchored ? anchored.hit : this.singleHit(this.hitAt(point), point), point };
    this.endMenu();
    this.menuState = { target, close };
    this.hoverWire(this.hovered);
    return {
      // What was clicked, for Signal.app's Show in items (ui/app/lib/show-in.js).
      hit: target.hit,
      items: schematicMenu(target.hit, this.menuContext(target.hit, point)),
      act: (id) => {
        if (this.menuState?.target === target) this.endMenu();
        this.focus({ preventScroll: true });
        this.menuAct(id, target);
      },
      closed: () => {
        if (this.menuState?.target === target) this.endMenu();
      },
    };
  }

  /**
   * A right click where no page menu claims the document (Signal.app's
   * does, `claimMenus`, and shows these items as the click reaches it) and
   * nothing took it before: this element's own menu.
   */
  ownMenu(event) {
    if (event.defaultPrevented || menusClaimed(this.ownerDocument)) return;
    const menu = this.contextMenu(event, () => this.menu.close());
    if (!menu) return;
    event.preventDefault();
    this.menu.show(menu.items, { x: event.clientX, y: event.clientY, pick: menu.act, closed: menu.closed, back: this });
  }

  /**
   * ContextMenu or Shift+F10: the menu of the selection (the background
   * without one, or when it is not drawn), at it, by way of a right click
   * on the drawing so that Signal.app's menu takes it as any other.
   */
  keyboardMenu() {
    if (!this.drawn) return;
    const anchored = this.menuAnchor();
    const rect = this.svg.getBoundingClientRect();
    this.keyMenu = anchored;
    try {
      this.svg.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, composed: true, cancelable: true, clientX: rect.left + anchored.point.x, clientY: rect.top + anchored.point.y }));
    } finally {
      this.keyMenu = null;
    }
  }

  /** The selection, where the keyboard's menu opens (`{hit, point}`, the point inside the view), or the background at the centre. */
  menuAnchor() {
    const s = this.selection;
    const level = s && this.partElement(s) ? this.levelOf(s.path) : null;
    const centre = { x: this.viewport.w / 2, y: this.viewport.h / 2 };
    if (!level) return { hit: { kind: 'background', path: '', level: '' }, point: centre };
    let at = centre;
    if (s.kind === 'instance' || s.kind === 'control') at = toScreen(level.transform, { x: s.node.x + s.node.w / 2, y: s.node.y + s.node.h / 2 });
    else if (s.kind === 'port') at = toScreen(level.transform, s.port);
    else if (s.kind === 'wire') at = toScreen(level.transform, s.wire.points[Math.floor(s.wire.points.length / 2)]);
    const point = { x: Math.max(0, Math.min(this.viewport.w, at.x)), y: Math.max(0, Math.min(this.viewport.h, at.y)) };
    return { hit: s, point };
  }

  /** What `schematicMenu` needs of `hit`, opened at `point`. */
  menuContext(hit, point) {
    const context = { editing: this.editor.editing, level: this.currentLevel(), around: aroundReason(this.drawn, hit), shown: shownFrame(this.drawn, hit) };
    // One of several selected: the menu's Delete selected removes them all.
    if (this.selected.length > 1 && has(this.selected, hit)) {
      const plan = deletePlan(this.selected);
      Object.assign(context, { group: this.selected.length, deleted: plan.deleted, tooLarge: tooLargeText(plan) });
    }
    if (hit.kind === 'background') context.addable = Boolean(paletteLevel(hit, this.drawn, point));
    // ADR 0046 §8: Group into slot moves the panel controls selected with the box (a marquee over both), else all of its own.
    if (hit.kind === 'instance') context.groupControls = groupControls(this.selected, hit)?.length ?? null;
    if (hit.kind === 'instance' && hit.node.composite) {
      context.open = this.drawn.open.has(hit.address);
      context.addable = context.open && Boolean(paletteLevel(hit, this.drawn, point));
      // A library composite (its inside not in `graph`) is not opened in place.
      context.opaque = !levelData(this.graph, insideKey(hit.node));
    }
    if (hit.kind === 'port') {
      context.connected = this.portOps(hit).length;
      // Wires of the level's exports reaching it (not edited here).
      const ends = (w) => (hit.port.direction === 'out' ? w.from : w.to);
      context.exported = (this.levelOf(hit.path)?.layout.wires ?? []).filter((w) => w.kind === 'export' && ends(w).node === hit.node.id && ends(w).port === hit.port.name).length;
      // A library composite's box pin: its inside is not in `graph`, so Go inside is off.
      context.opaque = hit.node.kind === 'instance' && Boolean(hit.node.composite) && !levelData(this.graph, insideKey(hit.node));
    }
    // ADR 0037, editable insides: inside a slot, its interface is edited from its frame too; its frame's wires are export ops.
    context.slotInside = isSlotInside(levelData(this.graph, this.currentLevel()));
    return context;
  }

  /** "Disconnect all" on pin `hit`: one op per connection of it at its level. */
  portOps(hit) {
    // A frame's pin has no connection of its own here: only exports reach it.
    if (hit.node.kind !== 'instance') return [];
    return disconnectOps(this.editor.levelGraph(hit.level), hit.node.name, hit.port);
  }

  /** The menu's target let go: no longer marked. */
  endMenu() {
    if (!this.menuState) return;
    this.menuState = null;
    this.hoverWire(this.hovered);
  }

  /** The menu closed by the schematic (a scroll, a zoom, its target gone), whichever menu shows it. */
  closeMenu() {
    const close = this.menuState?.close;
    this.endMenu();
    close?.();
  }

  /** Item `id` of the menu opened on `target` (`{hit, point}`). */
  menuAct(id, { hit, point }) {
    if (id === 'inspect') {
      this.select(hit.kind === 'group' ? hit.ports : [hit]);
      this.revealSide();
    } else if (id === 'trace') this.startTrace(hit);
    else if (id === 'delete-selected') this.deleteSelection();
    else if (id === 'show') {
      if (!this.openInPlace(hit)) this.showChip(hit.address);
    }
    else if (id === 'open') this.openInPlace(hit);
    else if (id === 'close') this.closeInPlace(hit.address);
    else if (id === 'enter') this.enter(hit);
    // A boundary pin's other side (2026-10-20): the frame's pin inside its composite, or its box's pin around it.
    else if (id === 'go-inside') this.reveal({ kind: 'pin', address: hit.address, side: 'frame' });
    else if (id === 'go-outside') this.reveal({ kind: 'pin', address: hit.address, side: 'box' });
    else if (id === 'copy-address') this.copy(hit.kind === 'wire' ? `${hit.from} → ${hit.to}` : hit.address);
    else if (id === 'delete') this.removePart(hit);
    else if (id === 'scale') {
      this.select([hit]);
      this.revealSide();
      this.editor.openScale();
    } else if (id === 'source' || id === 'target') this.goToEnd(hit, id === 'source' ? 'from' : 'to');
    else if (id === 'bound') this.goToBound(hit);
    else if (id === 'disconnect') {
      // Its connections as now known: a push since the menu opened may have taken them.
      const ops = this.portOps(hit);
      if (ops.length) this.editor.write(0, hit.level, ops);
      else this.say(`Nothing to disconnect at ${hit.address}`);
    }
    else if (id === 'add') this.editor.openPalette(point, paletteLevel(hit, this.drawn, point));
    // ADR 0037 §7: the slot items.
    else if (id === 'add-slot') this.editor.openAddSlot(point, paletteLevel(hit, this.drawn, point));
    else if (id === 'slot-load' || id === 'slot-replace') this.editor.openLoad(hit);
    else if (id === 'slot-unload') this.editor.unload(hit);
    else if (id === 'slot-map') this.editor.openMap(hit);
    else if (id === 'slot-interface') this.editor.openInterface(hit);
    else if (id === 'slot-save-template') this.editor.saveTemplate(hit);
    else if (id === 'slot-detach') this.editor.detach(hit);
    else if (id === 'slot-ungroup') this.editor.ungroup(hit);
    else if (id === 'slot-inside') this.enter(hit);
    else if (id === 'slot-interface-inside') this.editor.openInsideInterface();
    else if (id === 'make-interface') this.editor.makeInterface(hit);
    else if (id === 'group-slot') this.editor.groupSlot(hit, groupControls(this.selected, hit));
    else if (id === 'port-edit') this.editor.openInterface(hit, { port: hit.port.name });
    else if (id === 'port-remove' || id === 'port-remove-wires') this.editor.removePort(hit, id === 'port-remove-wires');
    else if (id === 'fit') this.fitTop();
    else if (id === 'reset-layout') this.resetLayout(this.currentLevel());
    else if (id === 'edit') this.editor.setEditing(!this.editor.editing);
  }

  copy(text) {
    const written = navigator.clipboard?.writeText(text);
    if (!written) this.say('Not copied: no clipboard here');
    else written.catch((error) => this.say(`Not copied: ${error.message}`));
  }

  /**
   * End `side` (`from`, `to`) of wire `hit`: its pin selected (an
   * instance's; an export's end on the frame has no card) and the view
   * centred on it, at the same zoom.
   */
  goToEnd(hit, side) {
    const level = this.levelOf(hit.path);
    const end = side === 'to' ? (hit.wire.target ?? hit.wire.to) : hit.wire[side];
    const node = level?.layout.nodes.find((n) => n.id === end.node);
    const port = (side === 'from' ? node?.outs : node?.ins)?.find((p) => p.name === end.port);
    if (!port) return;
    this.select([portHit(level, node, port)]);
    const at = toScreen(level.transform, port);
    this.setView(pan(this.view, this.viewport.w / 2 - at.x, this.viewport.h / 2 - at.y));
  }

  /** A panel control's first bound pin (of a top-level instance): selected and centred, at the same zoom. */
  goToBound(hit) {
    const level = this.levelOf(hit.path);
    const pin = hit.node.binds.find((b) => b.role);
    const node = pin ? level?.layout.nodes.find((n) => n.kind === 'instance' && n.name === pin.instance) : null;
    const port = (pin?.role === 'out' ? node?.outs : node?.ins)?.find((p) => p.name === pin.port);
    if (!port) return;
    this.select([portHit(level, node, port)]);
    const at = toScreen(level.transform, port);
    this.setView(pan(this.view, this.viewport.w / 2 - at.x, this.viewport.h / 2 - at.y));
  }

  resetLayout(level) {
    // ADR 0037, editable insides: a slot's read-only inside has no stored positions; only what was moved here goes.
    if (isPreviewLevel(level)) {
      this.moved.delete(level);
      this.layouts.delete(level);
      this.schedule();
      return;
    }
    const generation = graphGeneration(this.graph);
    const back = resetInverse(this.graph, level);
    const message = named(level === null ? { type: 'schematic.reset' } : { type: 'schematic.reset', level }, generation);
    this.connection?.request?.(message).then(
      () => {
        if (!back.length) return;
        // The way back, until something else is said: the positions written again as they were.
        this.say('Layout reset.');
        const button = html('button', { type: 'button', textContent: 'Put back' });
        button.addEventListener('click', async () => {
          this.say('');
          try {
            for (const move of back) await this.connection.request(named(move, generation));
            this.say('Layout put back');
          } catch (error) {
            this.say(`Not put back: ${error.message}`);
          }
        });
        this.message.append(button);
      },
      (error) => this.say(`Not reset: ${error.message}`),
    );
  }

  // The selection and the sidebar.

  /** `selected` (a list of hits; `[]` none) is the selection, shown in the sidebar and marked. */
  select(selected) {
    this.selected = selected;
    this.showSide();
    this.schedule();
  }

  /** ⌘A: every instance and connection of the level shown (the deepest breadcrumb's). */
  selectAll() {
    if (!this.drawn) return;
    const path = breadcrumbs(this.drawn).at(-1).path;
    this.select(allOf(this.levelOf(path)));
  }

  /**
   * The menu's and the sidebar's Delete (Edit patch) of part `hit`. The
   * open frame whose inside is edited (`shownFrame`, 2026-10-29) is deleted
   * from there, written at its level (`views`), and closed once written,
   * so the view leaves the inside that went. Never the Delete key's: a
   * click on an open frame's empty inside selects the frame, so Backspace
   * there would delete what is being edited (`deleteSelection` refuses it).
   */
  removePart(hit) {
    if (!this.editor.editing || hit?.kind !== 'instance' || !shownFrame(this.drawn, hit)) return this.editor.remove(hit);
    return this.editor.remove(hit, { views: [editLevel(this.drawn).level] }).then((ok) => {
      if (ok) this.closeInPlace(hit.address);
      return ok;
    });
  }

  /**
   * Delete (Edit patch) of the selection, or of a group from the menu: one
   * `patch` per level (`deletePlan`), written one after the other, each
   * once the last is answered; a refused one stops the rest.
   */
  async deleteSelection() {
    if (this.selected.length === 1) {
      this.editor.remove(this.selected[0]);
      return;
    }
    const plan = deletePlan(this.selected);
    // A patch is one message and one undo: one too large is not split, and nothing is written.
    if (plan.tooLarge.length) {
      this.editor.showNotice('Not written', tooLargeText(plan));
      return;
    }
    for (const { level, ops } of plan.patches) if (!(await this.editor.write(0, level, ops))) return;
  }
}
