// The shared NUI stage: one document over the game holding each resource's
// page as an iframe from that resource's own origin. Only the browser host
// drives it (window.__sixmStage); pages talk to it over their own MessagePort.
(() => {
'use strict';
const frames = new Map(); // resource name -> frame record
const ROUTE = /^[A-Za-z0-9_.-]{1,96}$/;
let order = 0, focusName = '', keyboard = false, active = false, focusedKey = '', zoom = 1;
const host = (m) => { try { window.ipc.postMessage(JSON.stringify(m)); } catch { /* host gone */ } };

function frameOf(source) {
  for (const f of frames.values()) if (source && f.el.contentWindow === source) return f;
  return null;
}
// A page's bridge says hello when its document starts; it gets a fresh port.
// Earlier ports of the frame stay open (a reload, or the page's own script
// saying hello again, must not lose what was already sent on them); they all
// come from this frame's origin only, and close when the frame goes.
const MAX_PORTS = 8;
window.addEventListener('message', (e) => {
  const f = frameOf(e.source);
  if (!f || e.origin !== f.origin || e.data?.sixm !== 'hello') return;
  const channel = new MessageChannel();
  const port = channel.port1;
  f.port = port;
  port.onmessage = ({data}) => fromPage(f, port, data);
  f.ports.push(f.port);
  while (f.ports.length > MAX_PORTS) { const old = f.ports.shift(); old.onmessage = null; old.close(); }
  f.el.contentWindow.postMessage({sixm: 'port'}, f.origin, [channel.port2]);
  for (const m of f.outbox.splice(0)) f.port.postMessage(m);
});
// A page's callback ids start at 1 again after a reload (same frame, same
// gen), so the host never sees them: each call gets the stage's own number,
// unique for the frame's life, and its reply goes back only on the port it
// came from, under the page's id. A reply for an earlier document then has
// no caller to reach.
const MAX_CALLS = 256;
function fromPage(f, port, m) {
  if (frames.get(f.name) !== f || !m || typeof m !== 'object') return;
  if (m.t === 'loaded') {
    if (!f.ready) { f.ready = true; host({op: 'ready', name: f.name, gen: f.gen}); }
  } else if (m.t === 'call') {
    if (Number.isSafeInteger(m.id) && m.id > 0 && typeof m.route === 'string' && ROUTE.test(m.route)
      && m.route !== '.' && m.route !== '..') {
      const id = ++f.calls;
      f.pending.set(id, {port, id: m.id});
      // A page that never gets answers can't grow this without end.
      if (f.pending.size > MAX_CALLS) f.pending.delete(f.pending.keys().next().value);
      host({op: 'call', name: f.name, gen: f.gen, id, route: m.route, data: m.data ?? null});
    }
  }
}
function toPage(f, m) { if (f.port) f.port.postMessage(m); else f.outbox.push(m); }

const pct = (x) => (x * 100).toFixed(4) + '%';
function style(f) {
  const s = f.el.style, focused = f.name === focusName;
  s.visibility = f.visible ? 'visible' : 'hidden';
  if (f.rect) {
    s.left = pct(f.rect[0]); s.top = pct(f.rect[1]); s.width = pct(f.rect[2]); s.height = pct(f.rect[3]);
  } else {
    s.left = '0'; s.top = '0'; s.width = '100%'; s.height = '100%';
  }
  // Stock menus follow the game's size: their page is zoomed (the iframe's box is not).
  s.zoom = f.menu && zoom !== 1 ? String(zoom) : '';
  // Only the focused page takes the mouse and the keys; pinned pages stay on top.
  s.pointerEvents = focused ? 'auto' : 'none';
  f.el.inert = !focused;
  f.el.tabIndex = focused ? 0 : -1;
  s.zIndex = String((f.pinned ? 2000000 : 0) + (focused ? 1000000 : 0) + f.order);
}
function layout() {
  for (const f of frames.values()) style(f);
  const f = frames.get(focusName);
  const key = f && keyboard && active && f.visible ? f.name + '#' + f.gen : '';
  if (key && key !== focusedKey) {
    // A frame that has the focus already (the view gave it back) is left as
    // it is: focusing it again sends the page's focus to its body.
    if (document.activeElement !== f.el) {
      f.el.focus({preventScroll: true});
      try { f.el.contentWindow.focus(); } catch { /* cross-origin focus is best effort */ }
    }
    // The page may have focused its input while it was inert (the bridge
    // focuses it again now); older bridges ignore this.
    toPage(f, {t: 'focus'});
  } else if (!key && document.activeElement && document.activeElement !== document.body) {
    document.activeElement.blur();
  }
  focusedKey = key;
}

const stage = {
  mount(name, gen, url, origin, visible, rect, pinned, menu) {
    stage.remove(name);
    const el = document.createElement('iframe');
    const f = {name, gen, origin, el, port: null, ports: [], outbox: [], ready: false, calls: 0, pending: new Map(),
      visible: !!visible, rect: rect || null, pinned: !!pinned, menu: !!menu, order: ++order};
    el.name = name; // the bridge reads its resource name from here
    el.title = name;
    el.setAttribute('sandbox', 'allow-scripts allow-same-origin');
    el.setAttribute('allow', 'autoplay');
    el.referrerPolicy = 'no-referrer';
    frames.set(name, f);
    style(f);
    el.src = url;
    document.body.append(el);
    layout();
  },
  remove(name) {
    const f = frames.get(name);
    if (!f) return;
    frames.delete(name);
    for (const p of f.ports) { p.onmessage = null; p.close(); }
    f.el.remove();
    if (focusName === name) focusedKey = '';
    layout();
  },
  msg(name, data) { const f = frames.get(name); if (f) toPage(f, {t: 'msg', data}); },
  reply(name, gen, id, data) {
    const f = frames.get(name);
    const call = f && f.gen === gen ? f.pending.get(id) : undefined;
    if (!call) return;
    f.pending.delete(id);
    // A port the frame has closed since takes nothing.
    if (f.ports.includes(call.port)) call.port.postMessage({t: 'reply', id: call.id, data});
  },
  show(name, visible) { const f = frames.get(name); if (f) { f.visible = !!visible; layout(); } },
  place(name, rect, pinned) { const f = frames.get(name); if (f) { f.rect = rect || null; f.pinned = !!pinned; layout(); } },
  zoom(z) { if (Number.isFinite(z) && z > 0) { zoom = z; layout(); } },
  focus(name, keys, isActive) { focusName = name || ''; keyboard = !!keys; active = !!isActive; layout(); },
  // For tests and `nui status`: what the stage has (never page contents), and
  // which page the mouse would reach at points given as fractions of the window.
  state(points) {
    const hit = ([x, y]) => {
      const el = document.elementFromPoint(x * innerWidth, y * innerHeight);
      return el instanceof HTMLIFrameElement ? el.name : '';
    };
    return {frames: [...frames.values()].map((f) => ({name: f.name, gen: f.gen, ready: f.ready,
      visible: f.visible, rect: f.rect, pinned: f.pinned, focused: f.name === focusName,
      zoom: Number(f.el.style.zoom || 1),
      z: Number(f.el.style.zIndex), pointer: f.el.style.pointerEvents, inert: f.el.inert,
      keys: document.activeElement === f.el})),
      hits: Array.isArray(points) ? points.map(hit) : []};
  },
};
Object.defineProperty(window, '__sixmStage', {value: Object.freeze(stage)});
})();
