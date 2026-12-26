// Presses, drags, the marquee and hovering.
// A part of <signal-schematic>’s class (ui/controls/schematic.js `withParts`): `this` is the schematic.

import { graphGeneration, named } from '../../lib/opening.js';
import { dragGroup, inside, marqueeStarts, moveMessages, toggled, union } from '../../lib/schematic-select.js';
import { isPreviewLevel } from '../../lib/slot.js';
import { DragFollow } from '../../lib/schematic-drag.js';
import { dragAction, editable, editLevel, openFrameHit } from '../../lib/schematic-open.js';
import { rebase, reroot } from '../../lib/schematic-scene.js';
import { hitTest, instanceHit } from '../../lib/schematic-hit.js';
import { converterText } from '../../lib/schematic-inspector.js';
import { pan, toLocal } from '../../lib/schematic-view.js';
import { bundleClick, bundleText, nearestWire } from '../../lib/schematic-bundle.js';
import { TYPE_NAMES } from '../../lib/schematic-controls.js';
import { dragTo, MAC } from './shared.js';

/** A press that moves less than this (px) is a click. */
const DRAG_PX = 3;

export class PointerPart {
  // Input.

  point(event) {
    const rect = this.svg.getBoundingClientRect();
    return { x: event.clientX - rect.left, y: event.clientY - rect.top };
  }

  pointerDown(event) {
    this.stopZoom();
    // A control-click is the Mac's right click: the context menu's, not a press.
    if (event.button !== 0 || (MAC && event.ctrlKey) || !this.drawn) return;
    // A slot's "+" pin (ADR 0037 §7): its interface editor, with a port to add on that side.
    const plus = event.target?.closest?.('[data-add-pin]');
    if (plus && this.editor.editing) {
      event.preventDefault();
      this.editor.addPort(plus.dataset.address, plus.dataset.addPin);
      return;
    }
    // Another press while one is held: the first is let go, as cancelled.
    if (this.gesture) this.cancelGesture();
    this.focus({ preventScroll: true });
    const at = this.point(event);
    // ADR 0047 §5: under the opaque plate the board is not hit (a press there pans).
    const hit = this.hitAt(at);
    this.svg.setPointerCapture?.(event.pointerId);
    // Shift or ⌘ adds to the selection or takes out of it.
    const additive = event.shiftKey || event.metaKey || (!MAC && event.ctrlKey);
    const base = { start: at, last: at, hit, moved: false, additive, pointer: event.pointerId };
    // Shift- or ⌘-drag (Ctrl-drag off a Mac) on the background: the marquee (a plain drag pans).
    // On the Deck (ADR 0051's amendment of 2026-11-02) the left button never pans: a plain drag there is a marquee.
    const deck = this.onDeck();
    if (marqueeStarts(hit, event, MAC, deck)) {
      this.gesture = { ...base, marquee: true, plain: !additive };
      return;
    }
    // Edit patch: a press on an output starts a connection (a Shift- or
    // ⌘-click selects the pin instead).
    // Patching and moving happen at the innermost open level only (M2.13-3): around it a press selects or pans.
    const own = editable(this.drawn, hit);
    if (!additive && own && this.editor.starts(hit)) {
      this.gesture = { ...base, connect: true };
      this.editor.connectStart(hit, at);
      return;
    }
    // The level's scale is kept from the start: a render during the drag
    // (a push, a zoom) may replace the group or close the level. A box of
    // a group selected moves the group's boxes of its level with it.
    // A panel control has no position of its own: a drag of it moves its host, which it rides beside (ui/lib/schematic-controls.js).
    // ADR 0047 §5: a via is where its control is on the plate: it does not move, a drag of it pans.
    const dragged = hit.kind === 'control' ? (hit.node.via ? null : this.controlHost(hit)) : hit;
    const k = dragged?.kind === 'instance' ? this.levelOf(dragged.path)?.transform.k : undefined;
    // A drag moves a box of the level edited; in Edit patch a box around it
    // is held (not moved, said so); anything else pans: empty space, an open
    // frame's body, and outside Edit patch a box that does not move (`dragAction`).
    const movable = Boolean(k && own && this.nodeGroup(dragged.address));
    const action = dragged ? dragAction({ hit: dragged, own, movable, frame: openFrameHit(this.drawn, dragged), editing: this.editor.editing, additive }) : 'pan';
    const follow = action === 'move' ? new DragFollow(dragged.level, dragGroup(this.selected, dragged)) : null;
    const held = action === 'hold';
    // The press's own part (`clicked`) is what a click selects; `hit` is what a drag moves.
    this.gesture = { ...base, hit: follow || held ? dragged : hit, clicked: hit, k, follow, held, still: deck && action === 'pan' };
  }

  /** What is at screen point `at`: under the opaque plate (ADR 0047 §5) the background, else the drawing's hit. */
  hitAt(at) {
    return this.board?.covered ? { kind: 'background', path: '', level: '' } : hitTest(this.drawn, at);
  }

  /** The instance hit of control `hit`'s host box, at its level; null when it is not laid out. */
  controlHost(hit) {
    const level = this.levelOf(hit.path);
    const node = level?.layout.nodes.find((n) => n.kind === 'instance' && n.name === hit.node.host);
    return node ? instanceHit(level, node) : null;
  }

  nodeGroup(address) {
    const cut = address.lastIndexOf('/');
    return this.groups.get(address.slice(0, cut))?.nodeCache.get(address.slice(cut + 1))?.el ?? null;
  }

  pointerMove(event) {
    const at = this.point(event);
    const gesture = this.gesture;
    if (!gesture) {
      this.hover(at);
      return;
    }
    if (event.pointerId !== gesture.pointer) return;
    if (!gesture.moved && Math.hypot(at.x - gesture.start.x, at.y - gesture.start.y) > DRAG_PX) {
      gesture.moved = true;
      // Its level drawn again unbundled, so that the wires of a box dragged follow it.
      if (gesture.follow) this.schedule();
    }
    if (gesture.connect) {
      this.editor.connectMove(at);
      return;
    }
    if (!gesture.moved) return;
    const last = gesture.last;
    gesture.last = at;
    if (gesture.marquee) this.showMarquee(gesture);
    else if (gesture.follow) this.scheduleDrag();
    else if (gesture.held) {
      // A box around the open composite (M2.13-3): not moved, and said so once.
      if (!gesture.said) this.say(`Not moved: ${gesture.hit.address} is around the open ${editLevel(this.drawn).path}; close it (×) first`);
      gesture.said = true;
    } else if (!gesture.still) this.setView(pan(this.view, at.x - last.x, at.y - last.y));
  }

  /** The marquee's rectangle on screen, from the press to the pointer (`{x, y, w, h}`, `w` and `h` positive). */
  marqueeRect(gesture) {
    const x = Math.min(gesture.start.x, gesture.last.x);
    const y = Math.min(gesture.start.y, gesture.last.y);
    return { x, y, w: Math.abs(gesture.last.x - gesture.start.x), h: Math.abs(gesture.last.y - gesture.start.y) };
  }

  showMarquee(gesture) {
    const r = this.marqueeRect(gesture);
    Object.assign(this.marquee.style, { transform: `translate(${Math.round(r.x)}px, ${Math.round(r.y)}px)`, width: `${Math.round(r.w)}px`, height: `${Math.round(r.h)}px`, visibility: 'visible' });
  }

  hideMarquee() {
    this.marquee.style.visibility = 'hidden';
  }

  levelOf(path) {
    return this.drawn.levels.find((l) => l.path === path);
  }

  pointerUp(event) {
    const gesture = this.gesture;
    if (!gesture || event.pointerId !== gesture.pointer) return;
    this.gesture = null;
    const at = this.point(event);
    if (gesture.connect && gesture.moved) {
      this.editor.connectEnd(this.hitAt(at));
      return;
    }
    if (gesture.connect) this.editor.cancelConnect();
    if (gesture.marquee) {
      this.hideMarquee();
      if (gesture.moved) {
        gesture.last = at;
        // What it takes (boxes, panel controls, the wires between the boxes) is added to the selection (a plain one's replaces it).
        const taken = inside(this.drawn, this.marqueeRect(gesture));
        this.select(gesture.plain ? taken : union(this.selected, taken));
        return;
      }
      // A plain press on the Deck's background that did not move: a click there (the selection let go).
      if (!gesture.plain) return;
    }
    if (!gesture.moved) {
      // The selection before a click, unless it is a double-click's second: a double-click gives it back (`doubleClick`).
      if (!this.secondClick(at, event.timeStamp, this.lastClick)) this.lastClick = { at, time: event.timeStamp, selected: this.selected };
      // The second click of a double-click on what the first opened or closed: the double-click's alone (`doubleClick`).
      if (this.secondClick(at, event.timeStamp)) return;
      const pressed = gesture.clicked ?? gesture.hit;
      const hit = pressed.kind === 'background' ? null : pressed;
      // A bundle (M2.13-2): its wires, selected together; they are then drawn on their own, so a second click takes one.
      // A collapsed port group (M2.13-2): its members, never one picked for the user.
      if (hit?.kind === 'group') {
        this.select(gesture.additive ? union(this.selected, hit.ports) : hit.ports);
        return;
      }
      if (hit?.kind === 'bundle') {
        this.select(gesture.additive ? union(this.selected, hit.wires) : bundleClick(this.selected, hit, () => this.singleHit(hit, at)));
        return;
      }
      if (gesture.additive) {
        if (hit) this.select(toggled(this.selected, hit));
      } else {
        this.select(hit ? [hit] : []);
        // A plain click on a closed composite's chip zooms into it (ADR 0047 §8);
        // one on its face only selects it (a click beside a knob would open it all the time; a double-click enters).
        if (!gesture.fromFace && this.openInPlace(hit)) this.lastToggle = { at, time: event.timeStamp, hit };
      }
      return;
    }
    // A drag whose level is no longer the innermost open one (a zoom opened another meanwhile) moves nothing (M2.13-3).
    if (gesture.follow && !editable(this.drawn, gesture.hit)) {
      gesture.follow.restore();
      this.schedule();
      this.say(`Not moved: ${gesture.hit.address} is around the open ${editLevel(this.drawn).path}`);
      return;
    }
    if (gesture.follow) {
      this.drop(gesture, at);
      // Its level bundled again.
      this.schedule();
    }
  }

  /**
   * A drag of `gesture` let go at `at`: every box it moved (its group's,
   * each by as much as the one dragged) kept until the pushed `graph` holds
   * it and written, one `schematic.move` (its `moves` form for a group).
   */
  drop(gesture, at) {
    const { node, level, path } = gesture.hit;
    gesture.last = at;
    const to = dragTo(gesture);
    const dx = to.x - node.x;
    const dy = to.y - node.y;
    const byName = new Map((this.layoutOf(level)?.nodes ?? []).filter((n) => n.kind === 'instance').map((n) => [n.name, n]));
    const moves = [];
    for (const name of gesture.follow.names) {
      const box = name === node.name ? node : byName.get(name);
      if (box) moves.push({ instance: name, x: box.x + dx, y: box.y + dy });
    }
    // Drawn at the next frame from the layout with them, which is what the
    // drag showed; kept while written (`pending`) and until a graph holds them.
    if (!this.moved.has(level)) this.moved.set(level, new Map());
    const kept = this.moved.get(level);
    for (const m of moves) kept.set(m.instance, { x: m.x, y: m.y, pending: true });
    const old = new Map(this.layouts);
    const before = (l) => old.get(l) ?? null;
    this.layouts.delete(level);
    // Inside a composite the view is in (its breadcrumb), that inside
    // stays where it is and the levels around it are fitted to it again;
    // elsewhere what did not move stays (and an inside seen from outside
    // is fitted to its box again).
    const viewed = this.view.path ?? '';
    const within = path !== '' && (viewed === path || viewed.startsWith(`${path}/`));
    this.view = within ? reroot(this.view, before, path) : rebase(this.view, before, (l) => this.layoutOf(l));
    // What the drag wrote put back (a cluster's label hidden shown again):
    // the redraw at the next frame, before it is painted, draws the boxes
    // and labels where they were let go.
    gesture.follow.restore();
    this.schedule();
    // ADR 0037, editable insides: a slot's read-only inside is not written; its boxes stay where they were let go for now.
    if (isPreviewLevel(level)) {
      for (const m of moves) kept.get(m.instance).pending = false;
      this.say('Moved here only: a read-only inside is written when an edit makes it the slot’s own');
      return;
    }
    // A group too large for one message goes as several (`moveMessages`).
    const gen = this.projectGen ?? 0;
    for (const message of moveMessages(level, moves)) {
      const mine = (message.moves ?? [message]).map((m) => [m.instance, kept.get(m.instance)]);
      const settle = (failed) => {
        // Written for a project no longer shown: its moves went with it.
        if (gen !== (this.projectGen ?? 0)) return;
        let changed = false;
        for (const [name, at] of mine) {
          if (kept.get(name) !== at) continue;
          at.pending = false;
          // Not written: the box goes back to where the graph has it.
          if (failed) changed = kept.delete(name) || changed;
        }
        if (changed) {
          this.layouts.delete(level);
          this.schedule();
        }
      };
      // ADR 0049: of the opening the graph shown is of.
      const request = this.connection?.request?.(named(message, graphGeneration(this.graph)));
      if (!request) settle(true);
      else
        request.then(
          () => settle(false),
          (error) => {
            settle(true);
            this.say(`Not moved: ${error.message}`);
          },
        );
    }
  }

  cancelGesture() {
    this.gesture?.follow?.restore();
    if (this.gesture?.follow) this.schedule();
    if (this.gesture?.marquee) this.hideMarquee();
    if (this.gesture?.connect) this.editor.cancelConnect();
    this.gesture = null;
    this.syncHalo();
  }

  hover(at) {
    if (!this.drawn) return;
    const hit = this.hitAt(at);
    this.hoveredPort = hit.kind === 'port' ? hit : null;
    this.hoverWire(hit.kind === 'wire' ? hit : null);
    // A closed composite's box or pin under the pointer: its pins say where they go inside.
    const box = (hit.kind === 'instance' || hit.kind === 'port') && hit.node.kind === 'instance' && hit.node.composite ? `${hit.path}/${hit.node.name}` : null;
    this.hoverBox(box && !this.drawn.open.has(box) ? box : null);
    if (hit.kind === 'port' && (hit.node.composite || hit.node.kind !== 'instance')) {
      // A boundary pin: its label's whole text, which a small box shows cut short.
      this.showTip(this.pinLabel(hit.node.kind === 'instance', hit.address, hit.port.name, true), at);
      return;
    }
    if (hit.kind === 'bundle') {
      this.showTip(bundleText(hit.bundle), at);
      return;
    }
    if (hit.kind === 'control') {
      // A panel control: what it is and what it binds.
      const node = hit.node;
      this.showTip([`${TYPE_NAMES[node.type] ?? node.type} “${node.name}” (panel)`, ...node.binds.map((b) => `${b.writes ? 'sets' : 'reads'} ${b.address}`)].join('\n'), at);
      return;
    }
    if (hit.kind === 'group') {
      // A collapsed port group (M2.13-2): its members; zoom in to take one.
      this.showTip([`${hit.label} (${hit.ports.length})`, ...hit.ports.map((p) => p.address)].join('\n'), at);
      return;
    }
    if (hit.kind !== 'wire') {
      this.hideTip();
      return;
    }
    const converters = hit.wire.converters ?? [];
    this.showTip(converters.length ? `${hit.from} → ${hit.to}: ${converters.map(converterText).join('; ')}` : `${hit.from} → ${hit.to}`, at);
  }

  /** `hit`, or for a bundle (M2.13-2) the hit of its wire nearest screen `point`: what a menu acts on, one wire. */
  singleHit(hit, point) {
    if (hit.kind !== 'bundle') return hit;
    const entry = this.levelOf(hit.path);
    const wire = nearestWire(hit.bundle, toLocal(entry.transform, point));
    return hit.wires.find((w) => w.wire === wire) ?? hit.wires[0];
  }

  showTip(text, at) {
    this.tip.textContent = text;
    this.tip.style.transform = `translate(${Math.round(at.x + 12)}px, ${Math.round(at.y + 12)}px)`;
    this.tip.style.visibility = 'visible';
  }

  /** The closed composite under the pointer (its address, or null): its pins' labels say where they go inside. */
  hoverBox(address) {
    if (this.hoveredBox === address) return;
    this.hoveredBox = address;
    this.drawLabels();
  }

  hideTip() {
    this.tip.style.visibility = 'hidden';
  }
}
