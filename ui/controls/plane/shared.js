// What the plane’s parts share: its layers, its stored switches, the small DOM helpers and what a hit selects.

import { cardOfEntry } from '../../lib/plane-file.js';
import { MARGIN_PX } from '../../lib/plane-zoom.js';
import { ENGINE_SELECTABLE, engineSelection, norm, wireKey } from '../../lib/plane-engine-edit.js';

export const SVG = 'http://www.w3.org/2000/svg';
/** The theme every panel links. */
export const THEME = new URL('../theme.css', import.meta.url).href;
/**
 * Whether the zoom decides the layer (ADR 0051 §8, the levels as nested
 * fades of one zoom) or the layer is chosen alone and the zoom only scales
 * (the owner's trial, 2026-11-01; the default). localStorage
 * `signal.plane.coupled` = "1" brings the coupled zoom back.
 */
export function zoomPicksLayer() {
  try {
    return globalThis.localStorage?.getItem('signal.plane.coupled') === '1';
  } catch {
    return false;
  }
}

/** The automation wires' arrowhead colours, by kind (the k-* classes' colours). */
export const ARROW_COLOURS = { audio: '#4fc3f7', control: '#b39ddb', gate: '#ff6b6b', frequency: '#c6e05a', events: '#3ecf8e', vector: '#f48fb1', generic: '#9aa4b2' };

/** The zoom lock (the bar's switch; per viewer, localStorage): the wheel scrolls up and down, the pointer zooms nothing. */
export const ZOOM_LOCK_KEY = 'signal.plane.zoomLock';
export function readZoomLock() {
  try {
    return globalThis.localStorage?.getItem(ZOOM_LOCK_KEY) === '1';
  } catch {
    return false;
  }
}
export function writeZoomLock(on) {
  try {
    globalThis.localStorage?.setItem(ZOOM_LOCK_KEY, on ? '1' : '0');
  } catch {
    // Storage blocked: the switch holds for this page only.
  }
}

/** The least opacity of the Setup's cables when a Stack is focused: seen behind the Wiring level's translucent Stack. */
export const CABLES_SURROUND = 0.6;
/** The layers in the bar, top to bottom (ADR 0051; the owner's names, 2026-11-01). */
export const LAYERS = [['setup', 'Project'], ['stack', 'Stack'], ['wiring', 'Wiring'], ['control', 'Control'], ['engine', 'Engine']];
export const LAYER_NAME = Object.fromEntries(LAYERS);
/** The bar's layers: the Project is the Stack layer's, not a button of its own (the owner's, 2026-11-02). */
/** The lines' corners on the Deck: 'chamfer' (45°, a circuit board's traces) or 'round'; localStorage `signal.plane.corners` overrides. */
export const CORNERS = (() => {
  try {
    return globalThis.localStorage?.getItem('signal.plane.corners') === 'round' ? 'round' : 'chamfer';
  } catch {
    return 'chamfer';
  }
})();
export const BAR_LAYERS = LAYERS.filter(([id]) => id !== 'setup');
/** The chosen layer's zoom limit out, relative to the focused Stack's fit. */
export const MIN_SCALE = 0.02;
/** The chosen layer's zoom limit in, relative to the focused Stack's fit, but at the Engine. */
export const MAX_LAYER_SCALE = 64;
/** The Engine's zoom limit in, relative to the focused Stack's fit: deep enough for chips inside chips, still bounded. */
export const DEEP_SCALE = 4096;
/** At most this many chips' insides kept built while off the stage (detached, out of the document); more are dropped and built again when needed. */
export const INSIDES_KEPT = 48;

/** The factor of one zoom key (`plane.zoom_in`, `plane.zoom_out`), about the stage's centre. */
export const KEY_ZOOM = 1.25;
/** Where the list of other devices' expanded state is kept, per viewer (localStorage; view state, never the project's). */
export const OTHERS_KEY = 'signal.plane.otherDevices';

export function othersExpanded() {
  try {
    return globalThis.localStorage?.getItem(OTHERS_KEY) === 'open';
  } catch {
    return false;
  }
}

export function svg(name, attributes = {}, text = null) {
  const node = document.createElementNS(SVG, name);
  for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, String(value));
  if (text !== null) node.textContent = text;
  return node;
}

/** A small screen: the button that puts its Stack or instrument on the screen (`fitOnScreen`). */
export function fitIcon(title, act) {
  const b = html('button', { type: 'button', className: 'fit-icon', title });
  b.innerHTML = '<svg viewBox="0 0 14 14" aria-hidden="true"><path d="M1 5V1h4M9 1h4v4M13 9v4H9M5 13H1V9"/></svg>';
  b.addEventListener('pointerdown', (event) => event.stopPropagation());
  b.addEventListener('click', (event) => {
    event.stopPropagation();
    act();
  });
  return b;
}

export function html(name, properties = {}) {
  return Object.assign(document.createElement(name), properties);
}

/** A view as `{k, x, y}` (an `ox`, `oy` view of ui/lib/schematic-view.js made plain). */
export function plain(view) {
  return { k: view.k, x: view.x - (view.ox ?? 0) * view.k, y: view.y - (view.oy ?? 0) * view.k };
}

/** The project's panel page, which the panel's relative URLs resolve from. */
export function pageBase() {
  try {
    return new URL('/project/main.html', globalThis.location?.href).href;
  } catch {
    return null;
  }
}




/** The kinds of item a press drags a cable from, and those a click selects. */
export const DRAG_FROM = new Set(['port', 'via', 'auto-pin', 'external']);
export const SELECTABLE = new Set(['cable', 'auto', 'leg', 'port', 'param', 'via', 'auto-pin', 'external', 'edge', 'box', ...ENGINE_SELECTABLE]);

/** A hit as the selection keeps it: by connection, address or instrument, so every level draws its own representative. */
export function selectionOf(hit) {
  if (!hit || !SELECTABLE.has(hit.kind)) return null;
  if (ENGINE_SELECTABLE.has(hit.kind)) return engineSelection(hit);
  if (hit.kind === 'cable') return { kind: 'cable', from: hit.cable.from, to: hit.cable.to, edge: Boolean(hit.cable.a.edge || hit.cable.b.edge) };
  if (hit.kind === 'auto') return { kind: 'auto', from: hit.auto.from, to: hit.auto.to, inner: hit.auto.inner, level: hit.auto.level };
  if (hit.kind === 'leg') return { kind: 'leg', address: hit.leg.address };
  if (hit.kind === 'port') return { kind: 'port', address: hit.port.address };
  if (hit.kind === 'param') return { kind: 'leg', address: hit.address };
  if (hit.kind === 'box') return { kind: 'instrument', entry: hit.entry };
  if (hit.kind === 'auto-pin' || hit.kind === 'external') return { kind: 'auto', from: hit.pin.address === hit.pin.from ? hit.pin.from : (hit.pin.from ?? hit.pin.address), to: null };
  return { kind: hit.kind, id: hit.id };
}

/** Whether drawn item `id` of Stack `s` draws `selection`, or a part of its net (`net`, ui/lib/plane-net.js `netOf`'s). */
export function selectedId(selection, id, s, net = null) {
  if (!selection) return false;
  const item = s.wiringItems?.find((i) => i.id === id) ?? s.controlItems?.find((i) => i.id === id);
  if (!item) return false;
  if (net && inNet(item, net, s)) return true;
  switch (selection.kind) {
    case 'cable':
      return (item.kind === 'cable' && item.cable.from === selection.from && item.cable.to === selection.to) || (item.kind === 'auto' && item.auto.from === selection.from && item.auto.to === selection.to);
    case 'auto':
      return item.kind === 'auto' && item.auto.from === selection.from && (selection.to === null || item.auto.to === selection.to);
    case 'leg':
      return (item.kind === 'leg' && item.leg.address === selection.address) || (item.kind === 'param' && item.address === selection.address);
    case 'port':
      return item.kind === 'port' && item.port.address === selection.address;
    case 'instrument':
      return item.kind === 'box' && item.entry === selection.entry;
    default:
      return item.id === selection.id;
  }
}

/** Whether a Wiring or Control item is a part of `net`: a cable or an automation wire of it, a port, a leg, its via or its pin on it. */
export function inNet(item, net, s) {
  const has = (address) => Boolean(address) && net.addresses.has(norm(address));
  switch (item.kind) {
    case 'cable':
      return net.wires.has(wireKey(item.cable.from, item.cable.to)) || (has(item.cable.from) && has(item.cable.to));
    case 'auto':
      return has(item.auto.from) || has(item.auto.to);
    case 'port':
      return has(item.port.address);
    case 'leg':
      return has(item.leg.address);
    case 'param':
      return has(item.address);
    case 'via':
      return Boolean(s.controlItems?.some((i) => i.kind === 'leg' && i.entry === item.entry && i.leg.control === item.control && has(i.leg.address)));
    case 'auto-pin':
      return has(item.pin.address);
    default:
      return false;
  }
}

/** A Stack layout's key: what the Wiring and Control layouts depend on. */
export function layoutKey(layout) {
  return `${layout.w} ${layout.rects.map((r) => `${r.entry}@${r.y}:${r.h}:${r.panel.x}:${r.panel.w}`).join(' ')}`;
}

export function opacity(element, value) {
  if (!element) return;
  const text = String(Math.round(value * 1000) / 1000);
  if (element.style.opacity !== text) element.style.opacity = text;
}

export function hide(element) {
  if (element && element.style.display !== 'none') element.style.display = 'none';
}

export function show(element) {
  if (element && element.style.display === 'none') element.style.display = '';
}

/**
 * The panel tree's node of `control` (measured on the opened card `entry`):
 * the card's node (by its index among the panel's cards), then its
 * controls of the same tag and `bind` in order, the one at the control's
 * place among the card's elements of that tag and bind.
 */
export function controlNode(tree, cards, entry, control) {
  const card = cardOfEntry(entry, cards);
  const grid = (tree?.children ?? []).find((c) => c.kind === 'cards');
  const node = grid?.children?.[card?.index ?? -1];
  if (!node) return null;
  // Counted over the whole card, as the walk below counts its node.
  const cardElement = control.element.closest('.face-panel > .signal-cards > *') ?? control.element.closest('.signal-card, section, signal-slot');
  const same = [...(cardElement?.querySelectorAll(control.tag) ?? [])].filter((e) => e.getAttribute('bind') === control.element.getAttribute('bind'));
  const nth = Math.max(0, same.indexOf(control.element));
  let n = 0;
  const walk = (x) => {
    for (const child of x.children ?? []) {
      if (child.kind === 'control') {
        if (child.tag === control.tag && (child.attributes?.bind ?? '') === (control.element.getAttribute('bind') ?? '')) {
          if (n === nth) return child;
          n++;
        }
      }
      const found = walk(child);
      if (found) return found;
    }
    return null;
  };
  return walk(node);
}

/** A view zoomed past the fit keeps Stack `rect` covering the stage vertically where it can. */
export function clampTop(view, rect, viewport) {
  if (!rect) return {};
  const top = rect.y * view.k + view.y;
  const height = rect.h * view.k;
  if (height < viewport.h - 2 * MARGIN_PX) return {};
  if (top > MARGIN_PX) return { y: view.y + MARGIN_PX - top };
  if (top + height < viewport.h - MARGIN_PX) return { y: view.y + viewport.h - MARGIN_PX - (top + height) };
  return {};
}
