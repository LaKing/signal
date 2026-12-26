// The classes written in parts (ui/lib/with-parts.js): every method is in one place, and each part's file imports what it names.

import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync } from 'node:fs';

const importsOf = (text) => [...text.matchAll(/^import \{(.*)\} from/gm)].flatMap((m) => m[1].split(',').map((x) => x.trim().split(' as ').pop()).filter(Boolean));
const declared = (text) => [...text.matchAll(/^(?:export )?(?:const|let|function|class) ([A-Za-z_]\w*)/gm)].map((m) => m[1]);

/** The least methods each class has: fewer read here would mean the test no longer sees them. */
for (const [cls, methods] of [['plane', 150], ['schematic', 130], ['panel-editor', 35], ['piano-roll', 40]]) {
  const dir = new URL(`./${cls}/`, import.meta.url);
  const files = [[`${cls}.js`, new URL(`./${cls}.js`, import.meta.url)], ...readdirSync(dir).map((f) => [`${cls}/${f}`, new URL(f, dir)])].map(([name, url]) => ({ name, url, text: readFileSync(url, 'utf8') }));

  test(`${cls}: a constant, class or function one of its files imports or declares is imported wherever another uses it`, () => {
    const known = new Set(files.flatMap((f) => [...importsOf(f.text), ...declared(f.text)]));
    for (const { name, text } of files) {
      const have = new Set([...importsOf(text), ...declared(text)]);
      const code = text.split('\n').filter((l) => !/^\s*(\/\/|\*|\/\*)|^export \{.*\} from/.test(l)).join('\n');
      // A word in lower case may be a variable of the file's own: only its call counts.
      for (const n of known) if (!have.has(n)) assert.doesNotMatch(code, new RegExp(`(?<![\\w$.\\-'])${n}${/^[A-Z]/.test(n) ? "(?![\\w$\\-'])" : '\\('}`), `${name} names ${n}, which it does not import`);
    }
  });

  test(`${cls}: no method is defined in two of its files`, () => {
    const seen = new Map();
    for (const { name, text } of files) {
      for (const [, method] of text.matchAll(/^ {2}(?:async |get |set )?([a-zA-Z]\w*)\([^\n]*\) \{$/gm)) {
        if (['constructor', 'if', 'for', 'while', 'switch', 'catch'].includes(method)) continue;
        assert.ok(!seen.has(method) || seen.get(method) === name, `${method} is in ${seen.get(method)} and ${name}`);
        seen.set(method, name);
      }
    }
    assert.ok(seen.size > methods, `${seen.size} methods found`);
  });

  test(`${cls}: every address its files load by is there`, () => {
    for (const { name, url, text } of files) {
      for (const [, path] of text.matchAll(/new URL\('([^']+)', import\.meta\.url\)/g)) assert.ok(existsSync(new URL(path, url)), `${name}: ${path}`);
    }
  });
}
