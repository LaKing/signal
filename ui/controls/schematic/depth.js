// The way into a composite and out of it: breadcrumbs, travel, what is open in place and how it fades.
// A part of <signal-schematic>’s class (ui/controls/schematic.js `withParts`): `this` is the schematic.

import { paletteLevel } from '../../lib/schematic-patch.js';
import { insideKey } from '../../lib/schematic-layout.js';
import { insideBanner, insideReason } from '../../lib/slot.js';
import { editLevel, pinOne, unpin } from '../../lib/schematic-open.js';
import { breadcrumbs, chain, drawnInside, MAX_DEPTH, nodeRect, reroot, risen, scene } from '../../lib/schematic-scene.js';
import { focus } from '../../lib/schematic-view.js';
import { ease, HIT_OPACITY, surroundOpacity, tween, ZOOM_MS, zoomInView } from '../../lib/board-zoom.js';
import { html, MARGIN_PX } from './shared.js';

/** A composite's inside fitted to the view keeps this far (px) from the left and right edges: room for its frame's labels, outside its pins. */
/** A second click within this long (ms) and DOUBLE_PX of a click that opened or closed a composite is the double-click's, not one of its own. */
const DOUBLE_MS = 500;

const DOUBLE_PX = 6;

/** A die the zoom opens fades in over at least this long (ms), however far past its band's start it opened (2026-10-31). */
const RISE_MS = 200;

export class DepthPart {
  drawCrumbs() {
    this.drawInsideNote();
    const crumbs = breadcrumbs(this.drawn);
    const key = `${this.graph.project}\n${crumbs.map((c) => c.path).join('\n')}`;
    if (key === this.crumbKey) return;
    this.crumbKey = key;
    // Nothing selected, the sidebar names the level shown.
    if (!this.selected.length) this.showSide();
    // The levels drawn, for the Deck's bar (its Layer buttons follow the zoom).
    this.dispatchEvent(new CustomEvent('signal-board-levels', { detail: crumbs.map((c) => ({ name: c.name, path: c.path })) }));
    this.crumbs.replaceChildren(
      ...crumbs.map((crumb, i) => {
        const button = html('button', { type: 'button', textContent: i === 0 ? this.graph.project ?? 'project' : crumb.name });
        button.addEventListener('click', () => this.goTo(crumb.path));
        return button;
      }),
    );
    this.fitCrumbs();
  }

  /**
   * The breadcrumbs cut in the middle to fit the toolbar (2026-10-22: never
   * wrapping over the drawing, nor scrolling): the top level and the
   * innermost stay, the ones after the first hidden one by one behind a
   * "…" until the rest fit (the last cut short, `text-overflow`, if even
   * that is too wide).
   */
  fitCrumbs() {
    const buttons = [...this.crumbs.children].filter((b) => b.tagName === 'BUTTON');
    this.crumbs.querySelector('.cut')?.remove();
    for (const b of buttons) b.hidden = false;
    if (buttons.length < 3 || this.crumbs.scrollWidth <= this.crumbs.clientWidth) return;
    const cut = html('span', { className: 'cut', textContent: '…' });
    buttons[0].after(cut);
    for (let i = 1; i < buttons.length - 1 && this.crumbs.scrollWidth > this.crumbs.clientWidth; i++) buttons[i].hidden = true;
    cut.title = buttons.filter((b) => b.hidden).map((b) => b.textContent).join(' / ');
  }

  /** ADR 0037, editable insides: the note over a slot's inside shown as the innermost level (`insideBanner`). */
  drawInsideNote() {
    const shown = editLevel(this.drawn);
    const note = this.graph && this.drawn ? insideBanner(this.graph, shown.level, shown.path || null) : null;
    const text = note?.text ?? '';
    if (this.insideNote.textContent !== text) this.insideNote.textContent = text;
    this.insideNote.classList.toggle('shown', Boolean(note));
    this.insideNote.classList.toggle('read-only', Boolean(note && !note.own));
  }

  /** The level shown: the deepest breadcrumb's (`""` the top level, else its composite). */
  currentLevel() {
    return this.drawn ? breadcrumbs(this.drawn).at(-1).level : '';
  }

  /**
   * Back out to the level at `path` (a breadcrumb; ADR 0047 §8): the view
   * travels until that level's chip fills it (the whole top level for the
   * top's), and what is open below it is left when it arrives.
   */
  goTo(path) {
    if (path === '') {
      if (!this.drawn || !this.pinned.size) {
        this.fitTop();
        return;
      }
      const from = reroot(this.view, (l) => this.layoutOf(l), '');
      this.travel({ ...from, path: '' }, { ...this.fitAll(), path: '' }, () => {
        this.pinned = new Set();
      });
      return;
    }
    const framed = this.frameView(path);
    const deeper = [...this.pinned].filter((open) => open !== path && open.startsWith(`${path}/`));
    const below = () => {
      for (const open of deeper) this.pinned.delete(open);
    };
    if (framed) this.travel(framed.from, framed.to, below);
    else {
      below();
      this.schedule();
    }
  }

  /**
   * The views (both in the coordinates of its parent level) from the view
   * now to the one that zooms into the chip at instance `path` (ADR 0047
   * §8, `zoomInView`): its package filling the stage, its die readable; null
   * when it is not drawn or has no inside.
   */
  frameView(path) {
    if (!this.drawn) return null;
    const cut = path.lastIndexOf('/');
    const parentPath = path.slice(0, cut);
    const parent = this.levelOf(parentPath);
    const node = parent?.layout.nodes.find((n) => n.kind === 'instance' && n.name === path.slice(cut + 1));
    const inner = node?.composite ? this.layoutOf(insideKey(node)) : null;
    const rect = nodeRect(this.drawn, path);
    if (!node || !inner || !rect) return null;
    // ADR 0047 §8 (the owner's verdict on 9e81dc8): the camera frames the package; its die is scaled into it.
    const dieK = parent.transform.k * drawnInside(node, inner).link.k;
    const target = rect;
    // In the parent level's own coordinates as drawn (the view's level may be shallower than it).
    const from = { ...parent.transform, path: parentPath };
    const to = { ...zoomInView(from, target, this.viewport, dieK, MARGIN_PX), path: parentPath };
    return { from, to };
  }

  /**
   * The view's travel from `from` to `to` (two views of one level's
   * coordinates) in ZOOM_MS (ADR 0047 §8; at once with reduced motion), and
   * `done` when it arrives. A press, the wheel or a key stops it where it is.
   */
  travel(from, to, done = null, progress = null) {
    this.stopZoom();
    this.zoomedOut = false;
    const reduced = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)')?.matches;
    if (reduced || typeof requestAnimationFrame !== 'function') {
      progress?.(1);
      this.setView(to);
      done?.();
      this.schedule();
      return;
    }
    const zoom = { from, to, start: null, done, progress };
    this.zooming = zoom;
    const step = (now) => {
      if (this.zooming !== zoom) return;
      zoom.start ??= now;
      const t = Math.min(1, (now - zoom.start) / ZOOM_MS);
      zoom.progress?.(ease(t));
      this.view = { ...tween(from, to, ease(t)), path: from.path };
      if (t >= 1) {
        this.zooming = null;
        zoom.done?.();
      } else requestAnimationFrame(step);
      this.render();
    };
    requestAnimationFrame(step);
  }

  /** The travel stopped where it is (a press, the wheel, a key, Fit). */
  stopZoom() {
    // What it would do on arriving is done at once (a die zoomed out of is left); the view stays where it is.
    const zoom = this.zooming;
    this.zooming = null;
    if (zoom) {
      zoom.progress?.(1);
      zoom.done?.();
    }
  }

  /**
   * Composite instance `hit` (a chip on the board) zoomed into (ADR 0047
   * §8, phase 3; formerly opened in place): its die is drawn in its package
   * (pinned, one per level, `pinOne`), and the view travels until the
   * package fills the stage and the die is readable, everything around
   * fading. Nothing moves. Whether it zooms: a library composite (its
   * inside unknown) does not.
   */
  /** Show Chip (the owner's, 2026-11-02): the view travels until the chip at `address` fills the stage; its inside shows as the zoom brings it. */
  showChip(address) {
    const hit = this.hitOfInstance?.(address);
    if (hit && this.openInPlace(hit)) return;
    const framed = this.frameView(address);
    if (framed) this.travel(framed.from, framed.to);
  }

  openInPlace(hit) {
    if (hit?.kind !== 'instance' || hit.node.kind !== 'instance' || !hit.node.composite) return false;
    // A package zoomed into already (a click on its die's empty space): selected only, the view where the person put it;
    // one whose die is still mostly transparent (2026-10-31: opened by the zoom, the click hitting its package) travels in.
    if (this.drawn?.open.has(hit.address) && !(this.levelOf(hit.address)?.opacity < HIT_OPACITY)) return false;
    if (!this.layoutOf(insideKey(hit.node)) || !chain((level) => this.layoutOf(level), hit.address)) return false;
    this.pinned = pinOne(this.pinned, hit.address);
    const framed = this.frameView(hit.address);
    if (framed) this.travel(framed.from, framed.to);
    else this.schedule();
    return true;
  }

  /**
   * Out of the chip at `address` (Escape, Close; ADR 0047 §8): the view
   * travels back until its parent fills the stage (its parent's chip
   * framed, or the whole top level), and its die, faded as it shrinks, is
   * left when it arrives.
   */
  closeInPlace(address) {
    const parent = address.slice(0, address.lastIndexOf('/'));
    // Asked again while travelling out of it (a second Escape): it is left now, and the travel goes on up a level.
    if (this.zooming?.leaving === address) {
      this.pinned = unpin(this.pinned, address);
      if (this.revealPinned) this.revealPinned = unpin(this.revealPinned, address);
      if (parent) this.closeInPlace(parent);
      return;
    }
    const leave = () => {
      this.pinned = unpin(this.pinned, address);
      if (this.revealPinned) this.revealPinned = unpin(this.revealPinned, address);
    };
    if (!parent) {
      const from = reroot(this.view, (l) => this.layoutOf(l), '');
      this.travel({ ...from, path: '' }, { ...this.fitAll(), path: '' }, leave);
      if (this.zooming) this.zooming.leaving = address;
      return;
    }
    const framed = this.frameView(parent);
    if (framed) {
      this.travel(framed.from, framed.to, leave);
      if (this.zooming) this.zooming.leaving = address;
    }
    else {
      leave();
      this.schedule();
    }
  }

  /**
   * Zoomed out past the innermost die's threshold (ADR 0047 §8: its text
   * under FADE_FROM_PX on screen) by the person (the wheel, a pinch, a key):
   * that level is left, as Escape leaves it. Whether one was.
   */
  leaveFaded() {
    if (!this.zoomedOut || this.zooming) return false;
    this.zoomedOut = false;
    // Innermost first, as far out as the zoom went (several thresholds at once): a die no longer shown at all (`shownOpacity` 0).
    let left = false;
    for (const level of [...(this.drawn?.levels ?? [])].reverse()) {
      if (!level.parent || level.opacity > 0) break;
      this.pinned = unpin(this.pinned, level.path);
      if (this.revealPinned) this.revealPinned = unpin(this.revealPinned, level.path);
      left = true;
    }
    return left;
  }

  /**
   * Zoomed in by the person (the wheel, a pinch, a key; 2026-10-31, the
   * owner: "the microscope view should appear by itself while zooming in"):
   * the chip whose die comes over its threshold about the zoom's point
   * opens (`risen`, pinned as a click pins it), and the chips in its die
   * the same way, recursively. Its die fades in by `shownOpacity`, the
   * curve zooming out fades it out by, from 0 where `leaveFaded` leaves it.
   * The selection is never touched. Whether one opened.
   */
  openRisen() {
    const anchor = this.zoomedIn;
    this.zoomedIn = null;
    if (!anchor || this.zooming || !this.drawn) return false;
    const layoutOf = (level) => this.layoutOf(level);
    let opened = false;
    for (let i = 0; i < MAX_DEPTH; i++) {
      const path = risen({ drawn: this.drawn, layoutOf, viewport: this.viewport, anchor });
      if (!path || this.pinned.has(path)) break;
      this.pinned = pinOne(this.pinned, path);
      this.drawn = scene({ layoutOf, view: this.view, viewport: this.viewport, pinned: this.pinned });
      opened = true;
      // One opened already past its band's start (a small project whose dies are readable fitted, a step of a mouse's
      // wheel across the whole band) does not pop in: it fades in over RISE_MS too (`applyRise`).
      const reduced = globalThis.matchMedia?.('(prefers-reduced-motion: reduce)')?.matches;
      if (!reduced && typeof requestAnimationFrame === 'function') (this.rising ??= new Map()).set(path, { start: null });
    }
    return opened;
  }

  /** Each die the zoom just opened shown at most as far as RISE_MS since it opened lets it (`openRisen`): the next frame asked for until it is whole. */
  applyRise() {
    if (!this.rising?.size || !this.drawn) return;
    const now = globalThis.performance?.now?.() ?? Date.now();
    let more = false;
    for (const [path, rise] of this.rising) {
      const level = this.drawn.levels.find((l) => l.path === path);
      rise.start ??= now;
      const ramp = Math.min(1, (now - rise.start) / RISE_MS);
      if (!level || ramp >= 1) {
        this.rising.delete(path);
        continue;
      }
      level.opacity = Math.min(level.opacity, ramp);
      more = true;
    }
    if (more) this.schedule();
  }

  /**
   * Each die drawn as far as its scale shows it (ADR 0047 §8: its text
   * fading in from 4 px to 7 px on screen), and what is around it in its
   * parent at `surroundOpacity` (down to about a fifth), the plate's face
   * with the top level's.
   */
  applyDepth() {
    let top = 1;
    for (const level of this.drawn?.levels ?? []) {
      const group = this.groups.get(level.path);
      if (!group?.g?.style) continue;
      const opacity = level.parent ? level.opacity : 1;
      const text = opacity < 1 ? String(Math.round(opacity * 1000) / 1000) : '';
      if (group.g.style.opacity !== text) group.g.style.opacity = text;
      const parent = level.parent && this.groups.get(level.parent.path);
      if (parent?.g?.style) {
        const around = String(Math.round(surroundOpacity(opacity) * 1000) / 1000);
        if (parent.g.style.getPropertyValue('--surround') !== around) parent.g.style.setProperty('--surround', around);
        const title = String(Math.round((1 - opacity) * 1000) / 1000);
        if (parent.g.style.getPropertyValue('--title') !== title) parent.g.style.setProperty('--title', title);
        if (level.parent.path === '') top = surroundOpacity(opacity);
      }
    }
    const plate = String(Math.round(top * 1000) / 1000);
    if (this.style && this.style.getPropertyValue('--signal-surround') !== plate) this.style.setProperty('--signal-surround', plate);
  }

  /** Whether a click at `at` (screen px, at `time`) is the second of a double-click whose first opened or closed a composite (`last`, else `lastToggle`). */
  secondClick(at, time, last = this.lastToggle) {
    return Boolean(last) && time - last.time <= DOUBLE_MS && Math.hypot(at.x - last.at.x, at.y - last.at.y) <= DOUBLE_PX;
  }

  doubleClick(event) {
    if (!this.drawn) return;
    // 2026-10-31 (the owner: "double-clicking a chip also changes the selection, so you cannot follow a signal into it"):
    // a double-click never changes the selection; what its first click selected is given back.
    const before = this.lastClick;
    this.lastClick = null;
    if (before && this.secondClick(this.point(event), event.timeStamp, before)) this.select(before.selected);
    // Its first click opened the composite (or closed it, by its ×): what it opened is entered, nothing else happens.
    const last = this.lastToggle;
    this.lastToggle = null;
    if (last && this.secondClick(this.point(event), event.timeStamp, last)) {
      if (last.hit) this.enter(last.hit);
      return;
    }
    const hit = this.hitAt(this.point(event));
    // Edit patch: the Add module browser, adding where the background or an open
    // composite's inside was double-clicked.
    const level = this.editor.editing ? paletteLevel(hit, this.drawn, this.point(event)) : null;
    if (level) {
      this.editor.openPalette(this.point(event), level);
      return;
    }
    // ADR 0037, editable insides: a slot whose content is a project does not open; it says why.
    const closed = hit.kind === 'instance' && hit.node.slot ? insideReason(hit.node.slot) : null;
    if (closed) this.say(`${hit.node.name}: ${closed}`);
    if (hit.kind !== 'instance' || !hit.node.composite) return;
    this.enter(hit);
  }

  /**
   * Composite instance `hit` zoomed into (a double-click, Enter, the
   * menu's Zoom into; ADR 0047 §8): as a click zooms (`openInPlace`). A
   * library composite (its inside unknown) is only focused.
   */
  enter(hit) {
    // Enter on a package zoomed into already frames it again.
    if (this.drawn?.open.has(hit.address)) {
      const framed = this.frameView(hit.address);
      if (framed) {
        this.travel(framed.from, framed.to);
        return;
      }
    }
    if (this.openInPlace(hit)) return;
    const rect = nodeRect(this.drawn, hit.address);
    if (rect) this.setView(focus(this.view, rect, this.viewport, MARGIN_PX));
  }
}
