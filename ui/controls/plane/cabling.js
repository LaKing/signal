// The plane’s hits, presses and drags: a cable, an automation wire, a leg or a wire’s end taken, drawn to the pointer and dropped (ADR 0051 §9).
// A part of <signal-plane>’s class (ui/controls/plane.js `withParts`): `this` is the plane.

import { instanceOf } from '../../lib/plane-instruments.js';
import { panBy, scrollStack, toPlane } from '../../lib/plane-zoom.js';
import { cableConnections, edgeCableMoves, pluggedCable } from '../../lib/plane-wiring.js';
import { bindMoveOps, rewireOps, engineTarget, norm } from '../../lib/plane-engine-edit.js';
import { hitItem } from '../../lib/plane-hit.js';
import { addConnection, removeConnection } from '../../lib/schematic-patch.js';
import { HIT_OPACITY } from '../../lib/board-zoom.js';
import { DRAG_FROM, selectionOf, svg } from './shared.js';

export class CablingPart {
  /** The drawing the pointer edits at this zoom: `wiring`, `control`, `engine`, or null (the more opaque one takes the press, ADR 0050 §6). */
  editedLevel() {
    const fades = this.fadesNow();
    if (fades.deep >= HIT_OPACITY) return this.stacks.get(this.focused)?.engines ? 'engine' : null;
    if (fades.sheet >= HIT_OPACITY && this.opened) return 'control';
    if (fades.board >= HIT_OPACITY) return 'wiring';
    return null;
  }

  /** The item of the edited drawing at screen point `at` (`hitItem`'s), with the drawing's name, or null. */
  hitAt(at) {
    const which = this.editedLevel();
    const s = this.stacks.get(this.focused);
    const rect = this.focusRect();
    if (!which || !s || !rect) return null;
    if (which === 'engine') {
      // Laid out for the graph now (a push since the last render draws it first), then: a card, a pin, a wire (inside a revealed chip too), else the empty space of a chip's body or an instrument.
      if (!this.enginesNow()) return null;
      const { items, revealed } = this.engineHitItems(s);
      const p = toPlane(this.view, at);
      const rects = s.engines.layouts.map((e) => ({ entry: e.entry, ...e.rect }));
      const hit = engineTarget(items, { x: p.x - rect.x, y: p.y - rect.y }, this.view.k, { revealed, rects });
      return hit ? { level: 'engine', ...hit } : null;
    }
    const items = which === 'control' ? s.controlItems : s.wiringItems;
    if (!items) return null;
    const p = toPlane(this.view, at);
    const hit = hitItem(items, { x: p.x - rect.x, y: p.y - rect.y }, this.view.k);
    return hit ? { level: which, ...hit.item } : null;
  }

  /** A press on an instrument's Control plane opens that instrument (its engine is the one the Engine layer shows). */
  adopt(hit) {
    if (!hit?.entry || hit.level !== 'control' || hit.entry === this.opened) return;
    this.opened = hit.entry;
    this.barKey = null;
  }

  /** The control at screen point `at` (its measured rectangle), or null. */
  controlAt(at) {
    const controls = [...(this.stacks.get(this.focused)?.controls?.values() ?? [])];
    const rect = this.focusRect();
    if (!controls.length || !rect) return null;
    const p = toPlane(this.view, at);
    const q = { x: p.x - rect.x, y: p.y - rect.y };
    return controls.flatMap((c) => c.controls).find((c) => q.x >= c.rect.x && q.x <= c.rect.x + c.rect.w && q.y >= c.rect.y && q.y <= c.rect.y + c.rect.h) ?? null;
  }

  /** Before a control sees a press: a pin, a via or a port under it starts a cable (ADR 0051 §9: patch cables at Wiring, automation and binds at Control). */
  pointerDownCapture(event) {
    if (this.overEditor(event)) return;
    if (event.button !== 0 || event.composedPath().includes(this.bar) || event.composedPath().includes(this.chooser)) return;
    this.closeChooser();
    const at = this.point(event);
    const pressed = this.hitAt(at);
    // An input's plug at Wiring: its cable grabbed by that end, to be pulled out or patched elsewhere (a click still selects the port).
    const plug = pressed?.level === 'wiring' && pressed.kind === 'port' ? pluggedCable(this.stacks.get(this.focused)?.wiringItems, pressed.port) : null;
    const hit = plug ? { level: 'wiring', ...plug } : pressed;
    const end = plug ? 'to' : this.grabbedEnd(hit, at);
    if (!hit || !(DRAG_FROM.has(hit.kind) || (hit.kind === 'e-pin' && this.engineEditing()) || end)) return;
    this.adopt(hit);
    event.stopPropagation();
    event.preventDefault();
    this.settleTravel();
    this.gesture = { hit, id: event.pointerId, start: at, moved: false, end, pressed };
    this.stage.setPointerCapture?.(event.pointerId);
  }

  pointerDown(event) {
    if (this.overEditor(event)) return;
    if (this.gesture || event.button !== 0 || event.composedPath().includes(this.bar) || event.composedPath().includes(this.chooser) || this.onControl(event)) return;
    // At the Setup level a press on a cable's device end or a Stack's out pin drags a Setup cable (ADR 0038, 0051 §3).
    if (event.button === 0 && this.level() === 'setup' && this.model && !this.onControl(event)) {
      const grabbed = this.setupCableAt(toPlane(this.view, this.point(event)));
      if (grabbed) {
        this.settleTravel();
        this.cableDrag = { ...grabbed, id: event.pointerId, start: this.point(event), moved: false, target: null };
        this.stage.setPointerCapture?.(event.pointerId);
        event.preventDefault();
        return;
      }
    }
    this.settleTravel();
    const at = this.point(event);
    // A wire, a cable or a box of the edited drawing: selected (by its connection or port, kept at every zoom); the empty sheet clears it.
    const hit = this.hitAt(at);
    this.adopt(hit);
    if (hit?.kind === 'cube' && this.editedLevel() === 'control') {
      this.gesture = { hit, id: event.pointerId, start: at, moved: false };
      return;
    }
    if (this.editedLevel()) this.select(selectionOf(hit));
    this.drag = { start: at, last: at, id: event.pointerId, moved: false };
  }

  pointerMove(event) {
    if (this.cableDrag && event.pointerId === this.cableDrag.id) {
      const at = this.point(event);
      if (!this.cableDrag.moved && Math.hypot(at.x - this.cableDrag.start.x, at.y - this.cableDrag.start.y) < 3) return;
      this.cableDrag.moved = true;
      this.dragged(at);
      this.scrollAtEdge(at);
      return;
    }
    if (this.gesture && event.pointerId === this.gesture.id) {
      const at = this.point(event);
      if (!this.gesture.moved && Math.hypot(at.x - this.gesture.start.x, at.y - this.gesture.start.y) < 3) return;
      if (!this.gesture.moved) this.stage.setPointerCapture?.(event.pointerId);
      if (!this.gesture.moved) {
        this.gesture.moved = true;
        this.markNear();
      }
      this.dragged(at);
      this.scrollAtEdge(at);
      return;
    }
    if (!this.drag && !event.buttons) return this.hover(event);
    if (!this.drag || event.pointerId !== this.drag.id) return;
    const at = this.point(event);
    const dx = at.x - this.drag.last.x;
    const dy = at.y - this.drag.last.y;
    this.drag.last = at;
    if (!this.drag.moved && Math.hypot(at.x - this.drag.start.x, at.y - this.drag.start.y) < 3) return;
    // Captured only once it drags: a press that does not move stays a click (a Stack's header focuses it).
    if (!this.drag.moved) this.stage.setPointerCapture?.(event.pointerId);
    this.drag.moved = true;
    // The layer chosen alone: the left button is each element's own action, never a pan (the owner's, 2026-11-02; the right or the middle button pans).
    if (this.layer) return;
    const level = this.level();
    const rect = this.focusRect();
    if (level === 'stack' && rect) this.setView(scrollStack(this.view, -dy, rect, this.viewport));
    else this.setView(panBy(this.view, dx, dy));
  }

  /** The cable being dragged drawn to the pointer at `at` (screen px), and where it would land. */
  dragged(at) {
    if (this.cableDrag) return this.dragSetupCable(toPlane(this.view, at));
    // A wire's end grabbed: the rubber from its other end, which stays.
    const g = this.gesture;
    if (!g) return;
    this.drawRubber(g.end ? (g.end === 'from' ? g.hit.points.at(-1) : g.hit.points[0]) : g.hit, at);
    const to = this.hitAt(at);
    this.drawHint(this.dropHint(g, to, at));
    this.pinTag(to?.level === 'wiring' && to.kind === 'port' ? to.port : null, at);
  }

  pointerUp(event) {
    if (this.cableDrag && event.pointerId === this.cableDrag.id) {
      this.stage.releasePointerCapture?.(event.pointerId);
      this.dropSetupCable(event);
      return;
    }
    if (this.gesture && event.pointerId === this.gesture.id) {
      const gesture = this.gesture;
      this.gesture = null;
      this.stage.releasePointerCapture?.(event.pointerId);
      this.clearRubber();
      this.pinTag(null);
      this.markNear();
      const at = this.point(event);
      if (gesture.moved && gesture.end) this.dropWireEnd(gesture.hit, gesture.end, at);
      else if (gesture.moved) this.dropCable(gesture.hit, at);
      else this.select(selectionOf(gesture.pressed ?? gesture.hit));
      return;
    }
    if (!this.drag || event.pointerId !== this.drag.id) return;
    this.drag = null;
    this.stage.releasePointerCapture?.(event.pointerId);
  }

  /**
   * Which end of a wire a press grabs (the owner's, 2026-11-04: every wire rewired by hand, at every layer): a Wiring
   * cable between two instruments, a Control automation of the top level, an Engine wire with Edit on; the end nearer the
   * press (`'from'` or `'to'`), or null for anything else.
   */
  grabbedEnd(hit, at) {
    // A control's leg into the engine (the package's level): its card's end moves, the connector's stays.
    if (hit?.kind === 'e-bind' && this.engineEditing() && !hit.prefix) return 'to';
    // A cable through the Stack's edge: its end inside the Stack moves, the edge's stays (the Setup moves that one).
    if (hit?.kind === 'cable' && hit.cable.a.edge && hit.cable.b.edge) return null;
    if (hit?.kind === 'cable' && hit.cable.a.edge) return 'to';
    if (hit?.kind === 'cable' && hit.cable.b.edge) return 'from';
    // Inside a chip, an export's wire and its parameter's leg move either end: the inner one, or the chip's own pin's.
    const movable = hit?.kind === 'cable' || (hit?.kind === 'auto' && hit.auto?.to && !hit.auto.inner) || ((hit?.kind === 'e-wire' || hit?.kind === 'e-bind') && this.engineEditing());
    if (!movable || !hit.points?.length) return null;
    const rect = this.focusRect();
    if (!rect) return null;
    const p = toPlane(this.view, at);
    const q = { x: p.x - rect.x, y: p.y - rect.y };
    const d = (r) => Math.hypot(q.x - r.x, q.y - r.y);
    return d(hit.points[0]) < d(hit.points.at(-1)) ? 'from' : 'to';
  }

  /** A wire's end dropped (`grabbedEnd`): onto a pin that fits, the connection moved there in one patch (one undo). */
  dropWireEnd(hit, end, at) {
    const to = this.hitAt(at);
    if (hit.kind === 'e-wire') return this.writeEngine(rewireOps(hit, end, to, this.graph?.composites?.[hit.patchLevel]));
    if (hit.kind === 'e-bind' && hit.prefix) return this.dropInnerBind(hit, to, at, end);
    if (hit.kind === 'e-bind') return this.dropBindLeg(hit, to, at);
    // A Wiring cable's end dropped where nothing is: pulled out, every connection it stands for removed (one undo).
    if (hit.kind === 'cable' && !to) return this.unplugCable(hit.cable);
    // On an instrument: which of its pins that fit, by name.
    if (hit.kind === 'cable' && to?.kind === 'box') return this.chooseEnd(hit, end, to.entry, at);
    return this.moveWireEnd(hit, end, to, at);
  }

  /** `dropWireEnd` of a Wiring cable on instrument `entry`: a list of its pins the end fits, each pick moves it there. */
  chooseEnd(hit, end, entry, at) {
    const item = (address, side) => ({ level: 'wiring', kind: 'port', port: { address, side, entry } });
    if (end === 'from') return this.chooseOutput(entry, at, (a) => this.moveWireEnd(hit, end, item(a, 'out'), at), hit.cable.to);
    return this.chooseInput(hit.cable.from, entry, at, (a) => this.moveWireEnd(hit, end, item(a, 'in'), at));
  }

  /** A wire's end moved onto `to` (`dropWireEnd`). */
  moveWireEnd(hit, end, to, at) {
    if (hit.kind === 'cable' && (hit.cable.a.edge || hit.cable.b.edge)) return this.dropEdgeCable(hit.cable, to);
    const old = hit.kind === 'cable' ? hit.cable : hit.auto;
    let from = old.from;
    let into = old.to;
    if (hit.kind === 'cable') {
      const want = end === 'from' ? 'out' : 'in';
      if (to?.kind !== 'port' || to.port.side !== want) return this.say(`Not moved: drop the cable’s ${end === 'from' ? 'source on an output' : 'end on an input'} of an instrument`);
      if (end === 'from') from = to.port.address;
      else into = to.port.address;
    } else if (end === 'to') {
      const target = this.controlAt(at);
      const bind = target?.writes ? target.binds[0] : null;
      if (!bind) return this.say('Not moved: drop the automation’s end on a control that drives a parameter');
      into = bind;
    } else {
      const source = to?.kind === 'auto-pin' ? to.pin.address : to?.kind === 'external' ? to.pin.from : null;
      if (!source) return this.say('Not moved: drop the automation’s source on an automation pin of the engine or an external cable');
      from = source;
    }
    if (from === old.from && into === old.to) return this.say('Not moved: it is already there');
    return this.writePatch([removeConnection(old.from, old.to), addConnection(from, into)], `${old.from} → ${old.to} moved: ${from} → ${into}`);
  }

  /**
   * A control's leg at the Engine dropped (`grabbedEnd`): onto a parameter's pin the control binds it, onto a card of the
   * package's level a chooser of the card's parameters (`panel.write`, as the Control layer's via dropped on the connector).
   */
  dropBindLeg(hit, to, at) {
    const control = this.controlFor(hit.entry)?.controls.find((c) => c.binds.some((b) => norm(b) === norm(hit.address)));
    if (!control) return this.say(`Not bound: no control of this instrument binds ${hit.address}`);
    const bind = (address) => {
      this.opened = hit.entry;
      return this.rebind(control, address, hit.address);
    };
    if (to?.kind === 'e-pin' && to.parameter && !to.prefix) return bind(to.address);
    if (to?.kind === 'e-card' && !to.prefix) {
      const inst = this.graph?.top?.instances?.find((i) => i.name === to.name);
      const list = (inst?.parameters ?? []).map((p) => p.address ?? `/${to.name}.${p.name}`);
      return this.openChooser(`Bind ${control.label || control.tag} to:`, list.map((a) => ({ text: a.replace(/^\//, ''), act: () => bind(a) })), at);
    }
    return this.say('Not bound: drop the leg on a card of the engine, or on a parameter’s pin');
  }

  /**
   * A cable through the Stack's edge with its inner end dropped (`grabbedEnd`): onto a port of the side it needs, every
   * connection it stands for moved there in one patch (one undo), their ends outside the Stack kept.
   */
  /** A Wiring cable pulled out (`dropWireEnd` onto nothing): the connections it stands for removed, in one patch. */
  unplugCable(cable) {
    const inStack = (address) => this.model?.stackOf?.get(instanceOf(address)) === this.focused;
    const gone = cableConnections(cable, this.graph?.top?.connections ?? [], inStack);
    if (!gone.length) return this.say('Not unplugged: no connection stands for this cable');
    const what = gone.length === 1 ? `${gone[0].from} → ${gone[0].to} unplugged` : `${gone.length} connections through the Stack’s edge unplugged`;
    return this.writePatch(
      gone.map((c) => removeConnection(c.from, c.to)),
      what,
    );
  }

  dropEdgeCable(cable, to) {
    const want = cable.b.edge ? 'out' : 'in';
    if (to?.kind !== 'port' || to.port.side !== want) return this.say(`Not moved: drop the cable’s end on ${want === 'out' ? 'an output' : 'an input'} of an instrument`);
    const inStack = (address) => this.model?.stackOf?.get(instanceOf(address)) === this.focused;
    const moves = edgeCableMoves(cable, this.graph?.top?.connections ?? [], inStack, to.port.address);
    if (!moves.length) return this.say('Not moved: it is already there');
    const ops = [...moves.map((m) => removeConnection(m.was.from, m.was.to)), ...moves.map((m) => addConnection(m.now.from, m.now.to))];
    const what = moves.length === 1 ? `${moves[0].was.from} → ${moves[0].was.to} moved: ${moves[0].now.from} → ${moves[0].now.to}` : `${moves.length} connections through the Stack’s edge moved to ${to.port.address}`;
    return this.writePatch(ops, what);
  }

  /**
   * A parameter export's leg inside a chip dropped: its inner end onto an inner parameter's pin, or a card of the chip's
   * level through a chooser of its parameters; its end on the chip's own pin (`end` `'from'`) onto another of its pins.
   */
  dropInnerBind(hit, to, at, end = 'to') {
    if (end === 'from') return to?.kind === 'e-pin' ? this.writeEngine(bindMoveOps(hit, to)) : this.say('Not moved: drop the chip’s end of the leg on another of the chip’s own pins');
    if (to?.kind === 'e-pin' && to.parameter && to.chip === hit.chip) return this.writeEngine(bindMoveOps(hit, to.local));
    if (to?.kind === 'e-card' && to.chip === hit.chip) {
      const inst = this.graph?.composites?.[hit.patchLevel]?.instances?.find((i) => i.name === to.name);
      const names = (inst?.parameters ?? []).map((p) => p.name);
      return this.openChooser(`${hit.prefix}.${hit.export} reaches:`, names.map((n) => ({ text: `${to.name}.${n}`, act: () => this.writeEngine(bindMoveOps(hit, `${to.name}.${n}`)) })), at);
    }
    return this.say('Not moved: drop the leg on a card inside the same chip, or on a parameter’s pin there');
  }

  /** The cable being drawn: from the pressed pin to the pointer (plane units, in the focused Stack). */
  drawRubber(hit, at) {
    const s = this.stacks.get(this.focused);
    const rect = this.focusRect();
    if (!s || !rect) return;
    const p = toPlane(this.view, at);
    const from = hit.kind === 'cube' ? { x: hit.x + hit.w, y: hit.y + hit.h / 2 } : { x: hit.x, y: hit.y };
    const line = s.rubber ?? svg('path', { class: 'rubber' });
    line.setAttribute('d', `M${from.x - 2} ${from.y - 2} L${p.x - rect.x - 2} ${p.y - rect.y - 2}`);
    // 2 px on screen at any zoom (the stage's CSS scale is no SVG transform: a non-scaling stroke would scale with it).
    line.style.strokeWidth = String(2 / this.view.k);
    if (!s.rubber) {
      s.rubber = line;
      s.rubberSvg.append(line);
    }
  }

  clearRubber() {
    for (const s of this.stacks.values()) {
      s.rubber?.remove();
      s.rubber = null;
      s.hint?.remove();
      s.hint = null;
    }
  }

  /**
   * Where the cable or the wire's end being dragged (`gesture`) would land if dropped now on `to` (`hitAt`'s at `at`): a
   * pin or a port `{x, y}`, a card, a box or a control `{x, y, w, h}` (plane units, in the focused Stack), or null where
   * it fits nothing. A hint only: the drop decides (and says why it refuses).
   */
  dropHint(g, to, at) {
    const point = (p) => ({ x: p.x, y: p.y });
    const box = (r) => ({ x: r.x, y: r.y, w: r.w, h: r.h });
    const control = () => {
      const c = this.controlAt(at);
      return c?.writes ? box(c.rect) : null;
    };
    const hit = g.hit;
    if (g.end) {
      const want = g.end === 'from' ? 'out' : 'in';
      if (hit.kind === 'cable') return to?.kind === 'port' && to.port.side === want ? point(to) : to?.kind === 'box' ? box(to) : null;
      if (hit.kind === 'auto') return g.end === 'to' ? control() : to?.kind === 'auto-pin' || to?.kind === 'external' ? point(to) : null;
      // ADR 0054: an input that takes a connection already is no target (but the wire's own end), nor inside a chip a
      // parameter an export sets (a control and a connection never both; the patch refuses it, `fan-in`).
      const taken = (pin) => pin?.side === 'in' && (pin.wired || (pin.bound && pin.prefix)) && !(g.end === 'to' && pin.address === hit.to);
      if (hit.kind === 'e-wire') return to?.kind === 'e-pin' && to.side === want && !taken(to) && (to.chip === hit.chip || (hit.frame && to.cardChip === hit.chip)) ? point(to) : null;
      if (hit.kind === 'e-bind' && !hit.prefix) return to?.kind === 'e-pin' && to.parameter && !to.prefix ? point(to) : to?.kind === 'e-card' && !to.prefix ? box(to) : null;
      if (hit.kind === 'e-bind' && g.end === 'from') return to?.kind === 'e-pin' && to.side === 'in' && to.cardChip === hit.chip ? point(to) : null;
      // Inside a chip an export's leg never onto a parameter a connection drives (ADR 0054).
      if (hit.kind === 'e-bind') return to?.kind === 'e-pin' && to.parameter && !to.wired && to.chip === hit.chip ? point(to) : to?.kind === 'e-card' && to.chip === hit.chip ? box(to) : null;
      return null;
    }
    if (hit.kind === 'port') {
      if (to?.kind === 'port' && to.port.side !== hit.port.side && to.port.entry !== hit.port.entry) return point(to);
      return to?.kind === 'box' && to.entry !== hit.port.entry ? box(to) : null;
    }
    if (hit.kind === 'via') return to?.kind === 'param' ? point(to) : to?.kind === 'cube' ? box(to) : null;
    if (hit.kind === 'auto-pin' || hit.kind === 'external' || hit.kind === 'cube') return control();
    if (hit.kind === 'e-pin') {
      if (to?.kind === 'e-pin' && to !== hit && !(to.side === 'in' && to.wired && hit.side === 'out') && (to.side !== hit.side || to.cardChip === hit.chip || hit.cardChip === to.chip)) return point(to);
      return to?.kind === 'e-card' && to.chip === hit.chip && to.name !== hit.card ? box(to) : null;
    }
    return null;
  }

  /** The drop's hint (`dropHint`'s) drawn over the focused Stack: a ring round a pin, an outline round a card; none for null. */
  drawHint(shape) {
    const s = this.stacks.get(this.focused);
    if (!s) return;
    if (!shape) {
      s.hint?.remove();
      s.hint = null;
      return;
    }
    // In screen px at the zoom now, set off as the rubber is (2 units).
    const k = this.view.k;
    const style = `stroke-width: ${3 / k}`;
    const ring = 'w' in shape ? svg('rect', { class: 'drop-hint', x: shape.x - 2 - 4 / k, y: shape.y - 2 - 4 / k, width: shape.w + 8 / k, height: shape.h + 8 / k, rx: 6 / k, style }) : svg('circle', { class: 'drop-hint', cx: shape.x - 2, cy: shape.y - 2, r: 10 / k, style });
    s.hint?.remove();
    s.hint = ring;
    s.rubberSvg.append(ring);
  }

  /**
   * A cable dropped (ADR 0051 §9): at Wiring, an output onto an input of
   * another instrument connects them (`patch`), onto an instrument a
   * chooser offers its inputs; at Control, a source (the cube's automation
   * pin, an external cable's pin, the cube itself through a chooser of the
   * engine's outputs) onto a control connects it to the control's bound
   * parameter (automation), and a control's via onto a connector pin or the
   * cube binds the control to that parameter (`panel.write`).
   */
  dropCable(from, at) {
    const to = this.hitAt(at);
    if (from.level === 'engine') return this.dropEngineWire(from, to, at);
    if (from.level === 'wiring') {
      const source = from.kind === 'port' ? from.port : null;
      if (!source) return;
      if (to?.kind === 'port' && to.port.side !== source.side && to.port.entry !== source.entry) {
        const [a, b] = source.side === 'out' ? [source.address, to.port.address] : [to.port.address, source.address];
        return this.writePatch([addConnection(a, b)], `${a} → ${b}`);
      }
      const entry = to?.kind === 'box' ? to.entry : to?.kind === 'port' ? to.port.entry : null;
      // Dropped beside the instruments (the channels, the Stack's edge, past it): what lies outside this Stack, as a list.
      if (!to || to.kind === 'edge') return this.chooseOutside(source, at);
      if (!entry || entry === source.entry) return this.say('Not connected: drop the cable on another instrument’s input or box');
      if (source.side === 'out') return this.chooseInput(source.address, entry, at);
      return this.chooseOutput(entry, at, (a) => this.writePatch([addConnection(a, source.address)], `${a} → ${source.address}`), source.address);
    }
    // Control.
    if (from.kind === 'via') {
      const control = this.controlFor(from.entry)?.controls.find((c) => c.id === from.control);
      if (!control) return;
      if (to?.kind === 'param') return this.rebind(control, to.address);
      if (to?.kind === 'cube' && to.entry === from.entry) return this.chooseParameter(control, at);
      return this.say('Not bound: drop the leg on a pin of the engine’s connector, or on the engine');
    }
    const target = this.controlAt(at);
    if (!target) return this.say('No automation: drop the cable on a control');
    const bind = target.writes ? target.binds[0] : null;
    if (!bind) return this.say(`Not connected: ${target.label || target.tag} reads, it drives nothing`);
    if (from.kind === 'cube') return this.chooseOutput(from.entry ?? this.opened, at, (a) => this.writePatch([addConnection(a, bind)], `${a} → ${bind}`), bind);
    const source = from.kind === 'auto-pin' ? from.pin.address : from.kind === 'external' ? from.pin.from : null;
    if (!source) return;
    if (from.kind === 'auto-pin' && from.pin.address.split('/').length > 2) return this.say(`${source} is inside the engine: connect it there, in its Engine`);
    this.writePatch([addConnection(source, bind)], `${source} → ${bind}`);
  }
}
