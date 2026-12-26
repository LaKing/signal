// What the parts of <signal-schematic> share: its sizes and times, and how an element is made.

import { dragPosition } from '../../lib/schematic-layout.js';

const SVG = 'http://www.w3.org/2000/svg';

/** A control-click is a right click on a Mac only. */
export const MAC = /Mac/i.test(globalThis.navigator?.userAgentData?.platform ?? globalThis.navigator?.platform ?? '');

/** A view's margin (px) on its other edges. */
export const MARGIN_PX = 24;

export function el(name, attributes = {}, text = null) {
  const node = document.createElementNS(SVG, name);
  for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, String(value));
  if (text !== null) node.textContent = text;
  return node;
}

export function html(name, properties = {}) {
  return Object.assign(document.createElement(name), properties);
}

/** Where the box a gesture drags goes (`dragPosition`). */
export function dragTo(gesture) {
  return dragPosition(gesture.hit.node, { x: gesture.last.x - gesture.start.x, y: gesture.last.y - gesture.start.y }, gesture.k);
}
