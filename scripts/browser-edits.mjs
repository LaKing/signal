// The plane's edits made by hand in a real browser, each with its manual way back: `node scripts/browser-edits.mjs [signal binary]`.
// A copy of projects/studio-poly is played on the null driver (no sound, no device) and served by `signal ui`; a headless Chrome
// (`CHROME`, else the installed one) presses, drags and picks as a person does. After each pair of an edit and its inverse the
// file it writes must be as it was: the same connections, the same bytes where the edit keeps the order. Exits 1 on the first
// edit that has no way back. The unit tests (`node --test ui/`) build no custom element, so only this one sees the whole path.

import { spawn } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const signal = resolve(process.argv[2] ?? join(process.env.CARGO_TARGET_DIR ?? join(root, 'target'), 'release/signal'));
const chrome = process.env.CHROME ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
for (const file of [signal, chrome]) {
  if (!existsSync(file)) {
    console.error(`browser-edits: ${file} is missing`);
    process.exit(1);
  }
}

const wait = (ms) => new Promise((r) => setTimeout(r, ms));
/** `get()`'s first truthy value, asked until `ms` passed. */
async function until(what, get, ms = 20000) {
  const end = Date.now() + ms;
  for (;;) {
    const value = await get();
    if (value) return value;
    if (Date.now() > end) throw new Error(`timed out: ${what}`);
    await wait(100);
  }
}

const temp = mkdtempSync(join(tmpdir(), 'signal-browser-'));
const project = join(temp, 'studio-poly');
cpSync(join(root, 'projects/studio-poly'), project, { recursive: true });
const setup = join(temp, 'setup.toml');
writeFileSync(setup, 'schema_version = 1\n');
const file = (name) => (existsSync(join(project, name)) ? readFileSync(join(project, name), 'utf8') : null);
const started = [];
let failed = false;
// A browser or a server that stops answering ends the run, and only what was started here.
setTimeout(() => {
  console.error('FAIL no end within four minutes');
  for (const p of started) p.kill('SIGKILL');
  process.exit(1);
}, 240000).unref();

try {
  // The server: its page's address (with the session's token, never printed) is the first line of its output.
  const server = spawn(signal, ['ui', project, '--driver', 'null', '--json', '--setup', setup], { stdio: ['pipe', 'pipe', 'pipe'] });
  started.push(server);
  let out = '';
  let err = '';
  server.stdout.on('data', (d) => (out += d));
  server.stderr.on('data', (d) => (err += d));
  const quiet = (text) => text.replace(/token=[^"&\s]*/g, 'token=***');
  const line = await until('signal ui', () => {
    if (server.exitCode !== null) throw new Error(`signal ui exited ${server.exitCode}: ${quiet(err)}`);
    return out.includes('\n') && out.split('\n')[0];
  }, 60000);
  const url = JSON.parse(line).url.replace('/#', '/ui/app/index.html#');

  const profile = join(temp, 'chrome');
  started.push(spawn(chrome, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--mute-audio', '--no-first-run', '--use-mock-keychain', 'about:blank'], { stdio: 'ignore' }));
  const port = await until('Chrome', () => existsSync(join(profile, 'DevToolsActivePort')) && readFileSync(join(profile, 'DevToolsActivePort'), 'utf8').split('\n')[0], 60000);
  const tab = await until('a page', async () => (await (await fetch(`http://127.0.0.1:${port}/json`)).json()).find((t) => t.type === 'page'));
  const ws = new WebSocket(tab.webSocketDebuggerUrl);
  await new Promise((ok, no) => {
    ws.addEventListener('open', ok);
    ws.addEventListener('error', no);
  });
  let seq = 0;
  const pending = new Map();
  const thrown = [];
  ws.addEventListener('message', (m) => {
    const got = JSON.parse(m.data);
    if (got.id) pending.get(got.id)?.(got);
    pending.delete(got.id);
    if (got.method === 'Runtime.exceptionThrown') thrown.push(quiet(got.params.exceptionDetails.exception?.description ?? got.params.exceptionDetails.text));
  });
  const send = (method, params = {}) =>
    new Promise((r) => {
      pending.set(++seq, r);
      ws.send(JSON.stringify({ id: seq, method, params }));
    });
  const run = async (expression) => {
    const r = await send('Runtime.evaluate', { expression: `(async()=>{const p=document.querySelector('signal-plane');${expression}})()`, awaitPromise: true, returnByValue: true });
    if (r.result?.exceptionDetails) throw new Error(quiet(r.result.exceptionDetails.exception?.description ?? 'the page threw'));
    return r.result?.result?.value;
  };
  const mouse = (type, at, button = 'left', buttons = 1) => send('Input.dispatchMouseEvent', { type, x: at.x, y: at.y, button, buttons, clickCount: 1 });
  const press = async (at) => {
    await mouse('mouseMoved', at, 'none', 0);
    await mouse('mousePressed', at);
  };
  const move = async (from, to) => {
    for (let i = 1; i <= 10; i++) await mouse('mouseMoved', { x: from.x + ((to.x - from.x) * i) / 10, y: from.y + ((to.y - from.y) * i) / 10 });
  };
  const drag = async (from, to) => {
    await press(from);
    await move(from, to);
    await mouse('mouseReleased', to, 'left', 0);
  };
  const click = async (at) => {
    await press(at);
    await mouse('mouseReleased', at, 'left', 0);
  };
  /** The visible button or menu item reading `label`, anywhere in the page's shadow trees: its middle, or null. */
  const labelled = (label) =>
    run(`const all=(r)=>[...r.querySelectorAll('*')].flatMap(e=>[e,...(e.shadowRoot?all(e.shadowRoot):[])]);
      const e=all(document).find(e=>(e.localName==='button'||e.getAttribute('role')==='menuitem')&&e.textContent.trim().startsWith(${JSON.stringify(label)})&&e.getBoundingClientRect().width>0);
      const b=e?.getBoundingClientRect();return b?{x:b.left+b.width/2,y:b.top+b.height/2}:null;`);
  const pick = async (label) => click(await until(`"${label}"`, () => labelled(label), 5000));
  const menu = async (at, label) => {
    await mouse('mouseMoved', at, 'none', 0);
    await mouse('mousePressed', at, 'right', 2);
    await mouse('mouseReleased', at, 'right', 0);
    await pick(label);
  };
  const said = () => run('return p.said?.textContent??null');
  const undo = async () => {
    await run('p.focus?.()');
    for (const type of ['keyDown', 'keyUp']) await send('Input.dispatchKeyEvent', { type, key: 'z', code: 'KeyZ', windowsVirtualKeyCode: 90, modifiers: 4 });
  };
  const wired = async () => JSON.stringify((await run('return p.graph.top.connections.map(c=>c.from+" > "+c.to)')).sort());
  /** Where every port of the Wiring is drawn. */
  const ports = () => run(`return JSON.stringify((p.stacks.get(p.focused)?.wiringItems??[]).filter(i=>i.kind==='port').map(i=>[i.port.side,i.port.address,i.x,i.y]))`);
  /** The plane shows connections `want` (sorted), its ports drawn for them and still, before the next step: the graph comes first, its layout after. */
  const settled = (what, want) =>
    until(`${what} (said: see below)`, async () => {
      if ((await wired()) !== want || !(await run('return p.laidOut===p.graphKey'))) return false;
      const drawn = await ports();
      await wait(300);
      return drawn === (await ports());
    }).catch(async (e) => {
      throw new Error(`${e.message}; the plane says: ${await said()}; its connections: ${await wired()}`);
    });
  const pin = (side, address) =>
    run(`const s=p.stacks.get(p.focused),q=p.focusRect(),b=p.stage.getBoundingClientRect(),i=s.wiringItems?.find(i=>i.kind==='port'&&i.port.side===${JSON.stringify(side)}&&i.port.address===${JSON.stringify(address)});
      return i?{x:b.left+p.view.x+(q.x+i.x)*p.view.k,y:b.top+p.view.y+(q.y+i.y)*p.view.k}:null;`);
  const stage = () => run('const b=p.stage.getBoundingClientRect();return {x:b.left,y:b.top,w:b.width,h:b.height}');
  /** A place on the stage at Wiring where a drop lands on nothing. */
  const empty = () =>
    run(`const b=p.stage.getBoundingClientRect();for(let y=b.height-70;y>70;y-=15)for(let x=70;x<b.width-70;x+=15)if(!p.hitAt({x,y})&&p.shadowRoot.elementFromPoint(b.left+x,b.top+y)?.closest?.('.bar')==null)return {x:b.left+x,y:b.top+y};return null;`);
  const level = async (name) => {
    await run(`p.goTo(${JSON.stringify(name)});`);
    await wait(1200);
    await run('p.settleTravel?.()');
    await wait(200);
  };
  const step = async (name, work) => {
    await work();
    if (thrown.length) throw new Error(`${name}: the page threw ${thrown.join('\n')}`);
    console.log(`ok   ${name}`);
  };

  await send('Runtime.enable');
  await send('Page.enable');
  await send('Emulation.setDeviceMetricsOverride', { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });
  await send('Page.navigate', { url });
  await until('the plane', () => run('return Boolean(p?.graph&&p.model&&p.stacks?.get(p.focused)?.layout)').catch(() => false), 60000);
  // Which graph the plane is laid out for: `recompute` runs once its files are read, after the graph is in.
  await run('const laid=p.recompute.bind(p);p.recompute=()=>{laid();p.laidOut=p.graphKey;};');
  await wait(1500);
  await level('wiring');

  const before = await wired();
  const without = (...gone) => JSON.stringify(JSON.parse(before).filter((c) => !gone.includes(c)));
  const cable = '/synth.out > /echo.in';
  const unplug = async () => {
    await drag(await pin('in', '/echo.in'), await until('an empty place', empty));
    await settled('unplugged', without(cable));
  };

  await step('a cable unplugged and plugged back', async () => {
    await unplug();
    await drag(await pin('out', '/synth.out'), await pin('in', '/echo.in'));
    await settled('plugged back', before);
  });
  await step('a cable unplugged and undone', async () => {
    const text = file('project.toml');
    await unplug();
    await undo();
    await settled('undone', before);
    if (file('project.toml') !== text) throw new Error('project.toml is not as it was after the undo');
  });
  await step('the output unplugged and plugged back from the list', async () => {
    // Pulled by its line (its plug is an output, which starts a new cable): both channels of the Stack's edge go.
    const line = await until('the output’s cable', () =>
      run(`const s=p.stacks.get(p.focused),q=p.focusRect(),b=p.stage.getBoundingClientRect();
        for(const i of s.wiringItems.filter(i=>i.kind==='cable'&&i.cable.b.edge&&i.cable.from==='/limiter.out'))for(let n=1;n<i.points.length;n++)for(let t=0.1;t<1;t+=0.1){
          const u=i.points[n-1],v=i.points[n],x=p.view.x+(q.x+u.x+(v.x-u.x)*t)*p.view.k,y=p.view.y+(q.y+u.y+(v.y-u.y)*t)*p.view.k,h=p.hitAt({x,y});
          if(h?.kind==='cable'&&h.cable.from==='/limiter.out')return {x:b.left+x,y:b.top+y};}
        return null;`), 5000);
    await drag(line, await until('an empty place', empty));
    const half = without('/limiter.out > /out.r');
    await settled('the output unplugged', without('/limiter.out > /out.l', '/limiter.out > /out.r'));
    for (const [channel, want] of [['out.l', half], ['out.r', before]]) {
      await drag(await pin('out', '/limiter.out'), await until('an empty place', empty));
      await pick(channel);
      await settled(`${channel} plugged back`, want);
    }
  });
  await step('a cable whose far end is off the stage: the plane scrolls under the drag', async () => {
    await unplug();
    // Zoomed on the output until the input lies off the stage.
    await run(`const s=p.stacks.get(p.focused),q=p.focusRect(),i=s.wiringItems.find(i=>i.kind==='port'&&i.port.address==='/synth.out');
      const k=Math.min(p.view.k*2,1);p.setView({k,x:p.viewport.w/2-(q.x+i.x)*k,y:p.viewport.h/2-(q.y+i.y)*k});`);
    await wait(500);
    if ((await run('return p.editedLevel()')) !== 'wiring') throw new Error(`not at Wiring but ${await run('return p.editedLevel()')}`);
    const s = await stage();
    const inside = (at) => at.x > s.x + 60 && at.x < s.x + s.w - 60 && at.y > s.y + 60 && at.y < s.y + s.h - 60;
    let to = await pin('in', '/echo.in');
    if (inside(to)) throw new Error('the far end is on the stage: this step tests nothing');
    let at = await pin('out', '/synth.out');
    await press(at);
    const edge = { x: Math.max(s.x + 3, Math.min(s.x + s.w - 3, to.x)), y: Math.max(s.y + 3, Math.min(s.y + s.h - 3, to.y)) };
    await move(at, edge);
    at = edge;
    await until('the far end scrolled on to the stage', async () => inside((to = await pin('in', '/echo.in'))), 15000);
    // Off the edge first, so it stands still.
    const middle = { x: s.x + s.w / 2, y: s.y + s.h / 2 };
    await move(at, middle);
    await wait(100);
    to = await pin('in', '/echo.in');
    await move(middle, to);
    await mouse('mouseReleased', to, 'left', 0);
    await settled('plugged back across the scroll', before);
  });
  await step('a Stack created, an instrument moved there and back, the Stack removed', async () => {
    await level('setup');
    await run('p.fitSetup();');
    await wait(1200);
    const text = file('ui/plane.toml');
    const s = await stage();
    const free = await run(`const b=p.stage.getBoundingClientRect();for(let y=b.height-60;y>60;y-=20)for(let x=60;x<b.width-60;x+=20){const e=p.shadowRoot.elementFromPoint(b.left+x,b.top+y);if(e&&(e===p.stage||e.closest?.('svg'))&&!e.closest?.('[data-stack],.box,.tray')&&!p.clockCandidateAt({x:(x-p.view.x)/p.view.k,y:(y-p.view.y)/p.view.k}))return {x:b.left+x,y:b.top+y};}return null;`);
    if (!free) throw new Error(`no empty place on the stage ${JSON.stringify(s)}`);
    await menu(free, 'Create new Stack');
    await until('the Stack', () => run('return p.model.plane.stacks.length===2&&p.layout.stacks.has("stack_2")'));
    // The last instrument, so the way back puts it where it was.
    const card = () => run(`for(const s of p.stacks.values()){const e=s.cards.get('card:master')??[...s.cards].find(([k])=>k.includes('master'))?.[1];if(e){const b=e.getBoundingClientRect();return {x:b.left+b.width/2,y:b.top+3};}}return null;`);
    const holder = () => run(`return p.model.plane.stacks.find(s=>s.instruments.some(e=>e.includes('master')))?.name??null`);
    await until('the master drawn', card);
    await menu(await card(), 'Move to Stack stack_2');
    await until('moved', async () => (await holder()) === 'stack_2');
    await wait(500);
    await menu(await until('the master drawn there', card), 'Move to Stack primary');
    await until('moved back', async () => (await holder()) === 'primary');
    await wait(500);
    const box = await run(`const r=p.layout.stacks.get('stack_2'),b=p.stage.getBoundingClientRect();return {x:b.left+p.view.x+(r.x+r.w/2)*p.view.k,y:b.top+p.view.y+(r.y+r.h/2)*p.view.k}`);
    await menu(box, 'Remove Stack');
    await until('removed', () => run('return p.model.plane.stacks.length===1'));
    if (file('ui/plane.toml') !== text) throw new Error('ui/plane.toml is not as it was');
  });
  console.log('browser-edits: every edit has its way back');
} catch (error) {
  failed = true;
  console.error(`FAIL ${error.message}`);
} finally {
  // Only what was started here.
  for (const p of started) p.kill();
  await wait(500);
  rmSync(temp, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 });
}
process.exit(failed ? 1 : 0);
