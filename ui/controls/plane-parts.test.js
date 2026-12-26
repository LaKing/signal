// The plane's class in parts (ui/controls/plane/): every method is in one place, and each part's file imports what it names.

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';

const dir = new URL('./plane/', import.meta.url);
const files = [['plane.js', new URL('./plane.js', import.meta.url)], ...readdirSync(dir).map((f) => [`plane/${f}`, new URL(f, dir)])].map(([name, url]) => ({ name, text: readFileSync(url, 'utf8') }));
const importsOf = (text) => [...text.matchAll(/^import \{(.*)\} from/gm)].flatMap((m) => m[1].split(',').map((x) => x.trim()).filter(Boolean));
const declared = (text) => [...text.matchAll(/^(?:export )?(?:const|function|class) ([A-Za-z_]\w*)/gm)].map((m) => m[1]);

test('a name one of the plane’s files imports or declares is imported wherever another names it', () => {
  const known = new Set(files.flatMap((f) => [...importsOf(f.text), ...declared(f.text)]));
  for (const { name, text } of files) {
    const have = new Set([...importsOf(text), ...declared(text)]);
    const code = text.split('\n').filter((l) => !/^\s*(\/\/|\*|\/\*)/.test(l)).join('\n');
    for (const n of known) if (!have.has(n)) assert.doesNotMatch(code, new RegExp(`(?<![\\w$.\\-])${n}(?![\\w$\\-])`), `${name} names ${n}, which it does not import`);
  }
});

test('no method of the plane is defined in two of its files', () => {
  const seen = new Map();
  for (const { name, text } of files) {
    for (const [, method] of text.matchAll(/^ {2}(?:async |get |set )?([a-zA-Z]\w*)\([^\n]*\) \{$/gm)) {
      if (['constructor', 'if', 'for', 'while', 'switch', 'catch'].includes(method)) continue;
      assert.ok(!seen.has(method) || seen.get(method) === name, `${method} is in ${seen.get(method)} and ${name}`);
      seen.set(method, name);
    }
  }
  assert.ok(seen.size > 150, `${seen.size} methods found`);
});
