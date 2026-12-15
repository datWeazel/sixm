// The shared stage's reply routing, without a browser: stage.js in Node with
// a stand-in window, one frame, its hello ports and the host's ipc.
//   node --test crates/sixm-nui-host/tests/stage_reply.test.cjs
'use strict';
const test = require('node:test');
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

function stage() {
  const listeners = [], sent = [], ports = [];
  const frameWindow = {postMessage: (_m, _o, [port]) => ports.push(port)};
  const focused = [];
  const el = () => ({style: {}, setAttribute() {}, remove() {}, focus() { focused.push(this); document.activeElement = this; },
    blur() { document.activeElement = document.body; }, contentWindow: frameWindow});
  const window = {
    addEventListener: (t, f) => t === 'message' && listeners.push(f),
    ipc: {postMessage: (s) => sent.push(JSON.parse(s))},
  };
  const document = {createElement: el, body: {append() {}}, activeElement: null};
  const context = {window, document, MessageChannel, HTMLIFrameElement: class {}, innerWidth: 1, innerHeight: 1};
  vm.runInNewContext(fs.readFileSync(path.join(__dirname, '../src/stage.js'), 'utf8'), context);
  const s = window.__sixmStage;
  s.mount('alpha', 7, 'https://alpha.nui/ui/index.html', 'https://alpha.nui', true, null, false, false);
  // The page's bridge says hello (at start, and again after a reload): a fresh port each time.
  const hello = () => {
    for (const f of listeners) f({source: frameWindow, origin: 'https://alpha.nui', data: {sixm: 'hello'}});
    const port = ports.at(-1), got = [];
    port.onmessage = ({data}) => got.push(data);
    return {port, got, call: (id, route) => port.postMessage({t: 'call', id, route, data: null})};
  };
  return {s, sent, hello, ports, focused, document};
}
const tick = () => new Promise((r) => setTimeout(r, 20));
const calls = (sent) => sent.filter((m) => m.op === 'call');

test('a reloaded page never gets a reply meant for the page before it', async (t) => {
  const {s, sent, hello, ports} = stage();
  t.after(() => { for (const p of ports) p.close(); });
  const first = hello();
  first.call(1, 'old');
  await tick();
  const second = hello(); // the page reloaded: same frame, same gen, ids from 1 again
  second.call(1, 'new');
  second.call(2, 'other');
  await tick();
  const [old, fresh, other] = calls(sent);
  assert.deepStrictEqual([old.route, fresh.route, other.route], ['old', 'new', 'other']);
  assert.strictEqual(new Set([old.id, fresh.id, other.id]).size, 3, 'the host sees distinct ids');
  // Replies out of order: each reaches its own port, under the page's own id.
  s.reply('alpha', 7, other.id, 'B');
  s.reply('alpha', 7, old.id, 'stale');
  s.reply('alpha', 7, fresh.id, 'A');
  await tick();
  assert.deepStrictEqual(second.got, [{t: 'reply', id: 2, data: 'B'}, {t: 'reply', id: 1, data: 'A'}]);
  assert.deepStrictEqual(first.got, [{t: 'reply', id: 1, data: 'stale'}], 'only the old document hears its own');
  // Once answered, the same reply goes nowhere; nor one for another gen.
  s.reply('alpha', 7, fresh.id, 'again');
  s.reply('alpha', 8, other.id, 'wrong gen');
  await tick();
  assert.strictEqual(second.got.length, 2);
});

test('a page that is never answered keeps a bounded list', async (t) => {
  const {s, sent, hello, ports} = stage();
  t.after(() => { for (const p of ports) p.close(); });
  const page = hello();
  for (let i = 1; i <= 300; i++) page.call(i, 'r');
  await tick();
  const all = calls(sent);
  assert.strictEqual(all.length, 300);
  s.reply('alpha', 7, all[0].id, 'dropped'); // the oldest made way
  s.reply('alpha', 7, all.at(-1).id, 'kept');
  await tick();
  assert.deepStrictEqual(page.got, [{t: 'reply', id: 300, data: 'kept'}]);
});

test('a page is told once when it gets the keys, to focus what it asked for', async (t) => {
  const {s, hello, ports} = stage();
  t.after(() => { for (const p of ports) p.close(); });
  const page = hello();
  const focus = () => page.got.filter((m) => m.t === 'focus').length;
  s.focus('alpha', false, true); // the mouse only
  s.focus('alpha', true, false); // the game isn't in front
  await tick();
  assert.strictEqual(focus(), 0);
  s.focus('alpha', true, true);
  s.focus('alpha', true, true); // nothing changed
  await tick();
  assert.strictEqual(focus(), 1);
  s.focus('', false, false);
  s.focus('alpha', true, true); // opened again
  await tick();
  assert.strictEqual(focus(), 2);
});

test('a frame that has the focus already is not focused again', async (t) => {
  const {s, hello, ports, focused, document} = stage();
  t.after(() => { for (const p of ports) p.close(); });
  hello();
  s.focus('alpha', true, true);
  assert.strictEqual(focused.length, 1, 'the frame is focused when it gets the keys');
  s.focus('', false, false);
  const frame = focused[0];
  document.activeElement = frame; // the view gave the focus back to the frame
  s.focus('alpha', true, true);
  assert.strictEqual(focused.length, 1, 'refocusing it would send the page to its body');
});
