// A custom element's class written in several files: each part a class of methods, made the element's own (ui/controls/plane.js, ui/controls/schematic.js).

/**
 * The methods and accessors of `parts` made `target`'s own: one element, its parts in files of their own.
 * A name in two of them is an error, never an override.
 */
export function withParts(target, parts) {
  for (const part of parts) {
    for (const [name, member] of Object.entries(Object.getOwnPropertyDescriptors(part.prototype))) {
      if (name === 'constructor') continue;
      if (Object.hasOwn(target.prototype, name)) throw new Error(`${target.name}: ${name} is defined twice (${part.name})`);
      Object.defineProperty(target.prototype, name, member);
    }
  }
}
