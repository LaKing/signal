// A panel’s content drawn: its rules, its tree made elements, a new version shown.

import { CONTAINERS, parseContent } from '../../lib/panel-tree.js';

let whitelist = null;

/** The whitelist (ui/lib/panel-whitelist.json), fetched once. */
export function loadWhitelist() {
  whitelist ??= fetch(new URL('../../lib/panel-whitelist.json', import.meta.url)).then((r) => {
    if (!r.ok) throw new Error(`the editor's whitelist did not load (${r.status})`);
    return r.json();
  });
  return whitelist;
}

/** A container's or text's class attribute, as the serialiser orders it. */
function classNameOf(required, classes) {
  const first = ['wide', 'scope'].filter((c) => classes.includes(c));
  return [required, ...first, ...classes.filter((c) => !first.includes(c))].filter(Boolean).join(' ');
}

/**
 * Draws `tree` into `panel`'s light DOM, reusing the elements of `elements`
 * (node id → element), so a control that stays keeps its streams; `ids`
 * gets each element's node id. Children are only re-ordered where they
 * changed. `attribute(name, value)`, if given, is what an attribute shows
 * (ADR 0046: a slot's part renders its binds rooted).
 */
export function render(panel, tree, rules, elements, ids, attribute = null) {
  const build = (node) => {
    let el = elements.get(node.id);
    if (node.kind === 'control') {
      if (el?.localName !== node.tag) el = document.createElement(node.tag);
      for (const name of rules.controls[node.tag] ?? []) {
        const value = attribute ? attribute(name, node.attributes[name]) : node.attributes[name];
        if (value === undefined) {
          if (el.hasAttribute(name)) el.removeAttribute(name);
        } else if (el.getAttribute(name) !== value) {
          el.setAttribute(name, value);
        }
      }
    } else if (node.kind === 'h1' || node.kind === 'h2' || node.kind === 'p') {
      if (el?.localName !== node.kind) el = document.createElement(node.kind);
      const name = classNameOf(null, node.classes ?? []);
      if (name) el.className = name;
      else el.removeAttribute('class');
      if (el.textContent !== node.text) el.textContent = node.text;
    } else {
      const { tag, name } = CONTAINERS[node.kind];
      if (el?.localName !== tag) el = document.createElement(tag);
      const className = classNameOf(name, node.classes ?? []);
      if (el.className !== className) el.className = className;
      // ADR 0047: a card's place on the plate.
      if (node.place === undefined || node.place === null) {
        if (el.hasAttribute('place')) el.removeAttribute('place');
      } else if (el.getAttribute('place') !== node.place) el.setAttribute('place', node.place);
      place(el, node.children.map(build));
    }
    elements.set(node.id, el);
    ids.set(el, node.id);
    return el;
  };
  place(panel, tree.children.map(build));
}

/** `parent`'s children made `children`, touching nothing when they already are. */
function place(parent, children) {
  // The text between them goes (the file's line breaks, its comments); an
  // element is moved only when its place changed, so the others stay
  // connected, their streams with them.
  for (const node of [...parent.childNodes]) if (node.nodeType !== 1) node.remove();
  children.forEach((child, i) => {
    const at = parent.children[i];
    if (at !== child) parent.insertBefore(child, at ?? null);
  });
  while (parent.children.length > children.length) parent.lastElementChild.remove();
}

/** Maps the elements already in `panel` to `tree`'s nodes where they match, so they are kept. */
export function adopt(panel, tree, elements) {
  const match = (node, el) => {
    if (!el) return;
    const tag = node.kind === 'control' ? node.tag : CONTAINERS[node.kind]?.tag ?? node.kind;
    if (el.localName !== tag) return;
    elements.set(node.id, el);
    const kids = [...el.children];
    (node.children ?? []).forEach((child, i) => match(child, kids[i]));
  };
  const kids = [...panel.children];
  tree.children.forEach((child, i) => match(child, kids[i]));
}

/** Shows the written panel `html` (a `panel.written` push) in a panel not being edited. */
export async function showWritten(panel, html, attribute = null) {
  const rules = await loadWhitelist();
  const parsed = parseContent(html, rules, { mode: 'read' });
  if (parsed.error) return parsed.error;
  const elements = new Map();
  adopt(panel, parsed.tree, elements);
  render(panel, parsed.tree, rules, elements, new WeakMap(), attribute);
  return null;
}
