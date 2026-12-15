// The bridge's focus replay, without a browser: its focus code in Node with
// a stand-in document whose focus() takes only while the frame has the focus.
//   node --test crates/sixm-nui-host/tests/bridge_refocus.test.cjs
'use strict';
const test = require('node:test');
const assert = require('node:assert');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

function page() {
  const src = fs.readFileSync(path.join(__dirname, '../src/bridge.js'), 'utf8');
  const block = src.slice(src.indexOf('const rawFocus'), src.indexOf('const rawFetch'));
  const frames = [], body = {id: 'body'}, on = {window: {}, document: {}};
  const listen = (where) => (type, f) => { (on[where][type] ||= []).push(f); };
  const fire = (where, type, e = {}) => { for (const f of on[where][type] || []) f(e); };
  const document = {activeElement: body, body, has: false, hasFocus() { return this.has; },
    addEventListener: listen('document')};
  class HTMLElement {
    constructor(id) { this.id = id; this.isConnected = true; this.hidden = false; }
    focus() { if (document.has && !this.hidden) document.activeElement = this; }
  }
  const clock = {t: 0}, performance = {now: () => clock.t};
  const context = {framed: true, document, HTMLElement, performance, requestAnimationFrame: (f) => frames.push(f),
    window: {addEventListener: listen('window')}};
  vm.runInNewContext(block + ';this.refocusSoon = refocusSoon;', context);
  const flush = () => { while (frames.length) frames.shift()(); };
  return {document, body, HTMLElement, refocusSoon: context.refocusSoon, flush, fire, clock};
}

test('every open focuses the box, not only the first', () => {
  const p = page(), line = new p.HTMLElement('line');
  for (let open = 1; open <= 4; open++) {
    line.focus(); // the page asks before its frame has the focus
    p.refocusSoon(); p.flush(); // the stage's word comes first: the tries run out
    p.document.has = true;
    p.refocusSoon(); p.flush(); // then the window gets the focus
    assert.strictEqual(p.document.activeElement, line, `open ${open}`);
    p.document.activeElement = p.body; p.document.has = false; // closed
  }
});

test('a box shown a few frames late still gets the focus', () => {
  const p = page(), line = new p.HTMLElement('line');
  line.hidden = true;
  line.focus();
  p.document.has = true;
  p.refocusSoon();
  line.hidden = false; // shown before the next frame
  p.flush();
  assert.strictEqual(p.document.activeElement, line);
});

test('what the page or the player focused since is left alone', () => {
  const p = page(), line = new p.HTMLElement('line'), other = new p.HTMLElement('other');
  line.focus();
  p.document.has = true;
  other.focus();
  p.refocusSoon(); p.flush();
  assert.strictEqual(p.document.activeElement, other);
});

test('focus sent back to the body by the stage focusing the frame again returns to the box', () => {
  // As the game's log showed: the box has the focus, then the frame is
  // focused again; the box loses it, the window blurs and is focused again.
  const p = page(), line = new p.HTMLElement('line');
  p.document.has = true;
  line.focus();
  assert.strictEqual(p.document.activeElement, line);
  p.document.activeElement = p.body;
  p.fire('document', 'focusout', {target: line, relatedTarget: null});
  p.document.has = false;
  p.fire('window', 'blur');
  p.document.has = true;
  p.fire('window', 'focus');
  assert.strictEqual(p.document.activeElement, line);
});

test('a page that gets the focus back much later is not sent to its old box', () => {
  // A page closed with its box focused, opened again later, focusing nothing.
  const p = page(), line = new p.HTMLElement('line');
  p.document.has = true;
  line.focus();
  p.document.activeElement = p.body;
  p.fire('document', 'focusout', {target: line, relatedTarget: null});
  p.document.has = false;
  p.fire('window', 'blur');
  p.clock.t += 2000;
  p.document.has = true;
  p.fire('window', 'focus');
  assert.strictEqual(p.document.activeElement, p.body);
});

test('a focus moved inside the page is not undone', () => {
  const p = page(), line = new p.HTMLElement('line'), other = new p.HTMLElement('other');
  p.document.has = true;
  line.focus();
  p.fire('document', 'focusout', {target: line, relatedTarget: other});
  other.focus();
  p.fire('window', 'blur');
  p.fire('window', 'focus');
  assert.strictEqual(p.document.activeElement, other);
});
