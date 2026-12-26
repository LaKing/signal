// What is marked on the drawing without building it again: faces, the selection, a wire under the pointer, a drag.
// A part of <signal-schematic>’s class (ui/controls/schematic.js `withParts`): `this` is the schematic.

import { reselectAll } from '../../lib/schematic-select.js';
import { portNet, wireNet } from '../../lib/board-net.js';
import { rebase } from '../../lib/schematic-scene.js';
import { hotAddresses } from '../../lib/schematic-face.js';
import { dragTo, el } from './shared.js';

/** Above this many parts selected, each is marked by its stroke alone. */
const MANY_MARKS = 64;

export class MarksPart {
  /** The plate measured again (ADR 0047 §5): the board laid out again, what did not move kept on screen. */
  relayoutTop() {
    this.facesResized();
  }

  /** The device view's state changed (a layer, a kind): drawn again. */
  redrawAll() {
    this.schedule();
  }

  /** The faces' content changed size (a part read, a skin loaded): laid out again at the measured sizes, what did not move kept on screen. */
  facesResized() {
    if (this.faceRelayout) return;
    this.faceRelayout = true;
    requestAnimationFrame(() => {
      this.faceRelayout = false;
      if (!this.graph) return;
      const old = new Map(this.layouts);
      this.layouts.clear();
      this.dieOrders?.clear();
      // Laid out again at the measured sizes: no layout before is kept.
      this.layoutEpoch = (this.layoutEpoch ?? 0) + 1;
      this.view = rebase(this.view, (level) => old.get(level) ?? null, (level) => this.layoutOf(level));
      this.selected = reselectAll(this.selected, (level) => this.layoutOf(level));
      this.schedule();
    });
  }

  /** The face controls bound to what the pointer is on, what is selected or a menu's target, lit. */
  lightFaces() {
    this.faces?.light(hotAddresses([...this.selected, this.menuState?.target.hit, this.hovered, this.hoveredPort]));
  }

  /** The level bars of every node drawn. */
  collectBars() {
    this.bars.clear();
    for (const drawn of this.groups.values()) {
      for (const { el: group } of drawn.nodeCache.values()) for (const [address, bar] of this.barsOf.get(group) ?? []) this.bars.set(address, bar);
    }
  }

  /** The element drawn for `hit` (an instance's group, a wire, a pin), or null when it is not drawn. */
  partElement(hit) {
    if (hit?.kind === 'instance') return this.nodeGroup(hit.address);
    if (hit?.kind === 'control') return this.groups.get(hit.path)?.nodeCache.get(hit.node.id)?.el ?? null;
    if (hit?.kind === 'wire') return this.groups.get(hit.path)?.wireCache.get(hit.wire.id)?.el ?? null;
    if (hit?.kind === 'port') {
      // A frame's pin: its frame's group, by the frame's id.
      const group = hit.node.kind === 'instance' ? this.nodeGroup(`${hit.path}/${hit.node.name}`) : (this.groups.get(hit.path)?.nodeCache.get(hit.node.id)?.el ?? null);
      for (const pin of group?.querySelectorAll('.pin') ?? []) {
        if (pin.dataset.address === hit.address && pin.dataset.direction === hit.port.direction) return pin;
      }
      // A member of a collapsed group (M2.13-2): the group's pin is what is drawn of it.
      for (const pin of group?.querySelectorAll('.pin') ?? []) {
        if (pin.dataset.members?.split(' ').includes(hit.address) && pin.dataset.direction === hit.port.direction) return pin;
      }
    }
    return null;
  }

  /** Class `name` on `element` alone, written only when it moves. */
  mark(name, element) {
    const had = this.marked[name];
    if (had === element) return;
    had?.classList.remove(name);
    element?.classList.add(name);
    this.marked[name] = element;
  }

  /** Class `selected` on `elements` (a Set) alone, each written only when it changes. */
  markSelected(elements) {
    for (const had of this.marked.selected) if (!elements.has(had)) had.classList.remove('selected');
    for (const element of elements) if (!this.marked.selected.has(element)) element.classList.add('selected');
    this.marked.selected = elements;
  }

  /** The selection, and a menu's target or the wire under the pointer, marked on their elements (built again or not). */
  applyMarks() {
    this.svg.classList.toggle('many', this.selected.length > MANY_MARKS);
    this.markSelected(new Set(this.selected.map((s) => this.partElement(s)).filter(Boolean)));
    this.mark('hover', this.partElement(this.menuState?.target.hit ?? this.hovered));
    this.syncHalo();
    this.lightFaces();
  }

  /** The wire under the pointer (a hit, or null), marked. */
  hoverWire(hit) {
    this.hovered = hit;
    this.mark('hover', this.partElement(this.menuState?.target.hit ?? hit));
    this.lightFaces();
  }

  /**
   * Each selected wire drawn again above the other wires of its level,
   * thick, over a soft halo: two paths in the level's overlay (between its
   * wires and its boxes) with the wire's own `d`, copied whenever it
   * differs (a new bake, a drag that rewrites it, a cancelled drag).
   * Nothing else is written: the wire keeps its place among the others.
   * Each selected pin (a disc; not one drawn as a polygon, past 1e7 px)
   * gets a ring of twice its radius in its box's group, which a drag moves
   * with the box. What is no longer selected or drawn loses its own.
   */
  syncHalo() {
    const rings = new Map();
    const halos = new Map();
    // A wire raised over the others of its level (in `path`), in its tone.
    const raise = (path, wire, element) => {
      const overlay = this.groups.get(path)?.overlay;
      if (!overlay || !element || halos.has(element)) return;
      const halo = this.halos.get(element) ?? { under: el('path', { class: 'halo' }), over: el('path') };
      const { under, over } = halo;
      if (under.parentNode !== overlay) overlay.append(under, over);
      const d = element.getAttribute('d');
      if (over.getAttribute('d') !== d) {
        under.setAttribute('d', d);
        over.setAttribute('d', d);
      }
      const entry = this.drawn?.levels.find((l) => l.path === path);
      const classes = ['wire', entry ? this.toneClass(entry, wire) : wire.shape, wire.dashed ? 'dashed' : '', 'raised'].filter(Boolean).join(' ');
      if (over.getAttribute('class') !== classes) over.setAttribute('class', classes);
      halos.set(element, halo);
    };
    for (const s of this.selected.length > MANY_MARKS ? [] : this.selected) {
      const element = this.partElement(s);
      // ADR 0047 phase 4: a pin selected on a board shows its net, outside its package and inside its die together.
      if (s.kind === 'port' && this.drawn) {
        for (const { path, wire } of portNet(this.drawn.levels, s)) {
          if (!this.drawn.levels.find((l) => l.path === path)?.layout.board) continue;
          raise(path, wire, this.groups.get(path)?.wireCache.get(wire.id)?.el ?? null);
        }
      }
      // 2026-10-31: a selected wire followed into a die drawn at its end (the zoom opened it) is raised there too.
      if (s.kind === 'wire' && this.drawn) {
        for (const { path, wire } of wireNet(this.drawn.levels, s)) raise(path, wire, this.groups.get(path)?.wireCache.get(wire.id)?.el ?? null);
      }
      if (!element) continue;
      if (s.kind === 'port' && element.localName === 'circle') {
        const ring = this.rings.get(element) ?? el('circle', { class: 'ring' });
        if (ring.parentNode !== element.parentNode) element.parentNode.append(ring);
        for (const [name, value] of [['cx', element.getAttribute('cx')], ['cy', element.getAttribute('cy')], ['r', String(2 * Number(element.getAttribute('r')))]]) {
          if (ring.getAttribute(name) !== value) ring.setAttribute(name, value);
        }
        rings.set(element, ring);
      } else if (s.kind === 'wire') raise(s.path, s.wire, element);
    }
    for (const [element, ring] of this.rings) if (rings.get(element) !== ring) ring.remove();
    for (const [element, halo] of this.halos) {
      if (halos.get(element) === halo) continue;
      halo.under.remove();
      halo.over.remove();
    }
    this.rings = rings;
    this.halos = halos;
  }

  /**
   * A drag in progress: its box, the wires that change with it and an open
   * composite's inside follow it, in place (ui/lib/schematic-drag.js),
   * built again or not. The box moves in whole layout units, as it is
   * stored, so the release draws it where it was let go. Cheap when nothing
   * moved: a redraw during the drag (a stream frame) writes nothing.
   */
  applyDrag() {
    const gesture = this.gesture;
    if (!gesture?.follow || !gesture.moved || !this.drawn) return;
    gesture.follow.apply({ layout: this.layoutOf(gesture.hit.level), levels: this.drawn.levels, groups: this.groups, to: dragTo(gesture) });
    this.syncHalo();
    // The faces of the boxes dragged ride with them.
    this.faces?.sync(this.drawn);
  }

  /** The drag's next step at the next frame: one per frame, however many moves. */
  scheduleDrag() {
    if (this.dragPending) return;
    this.dragPending = true;
    requestAnimationFrame(() => {
      this.dragPending = false;
      this.applyDrag();
    });
  }
}
