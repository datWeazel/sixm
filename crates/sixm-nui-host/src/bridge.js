// Trusted bootstrap, inserted by the browser host before resource code.
// Two modes: a page alone in its own view (the reserved SixM panes) talks to
// the host directly; a resource page is an iframe of the shared NUI stage and
// talks to the stage document over a MessagePort the stage hands it.
(() => {
'use strict';
const stageOrigin = "__STAGE_ORIGIN__", framed = stageOrigin.startsWith('https://');
let name = __RESOURCE_NAME__, origin = __RESOURCE_ORIGIN__;
if (framed) {
  // Every frame of the shared view runs this; only a resource's own iframe
  // (its own origin, a direct child of the stage) gets the bridge.
  if (window.top === window || window.parent !== window.top || location.origin === stageOrigin
    || !/^https:\/\/sixmnui\.r[0-9]+-[0-9]+\.localhost$/.test(location.origin)) return;
  name = String(window.name); origin = location.origin;
  if (!/^[A-Za-z0-9_-]{1,64}$/.test(name)) return;
  // Chromium gives an iframe whose used colour scheme differs from its
  // embedder's (the stage is "normal") an opaque backdrop: a page with
  // `:root{color-scheme:dark}` would paint the whole game dark. Keep every
  // page's root scheme "normal" and its root clear; body backgrounds stay.
  let watched = [null, null];
  const scheme = new MutationObserver(() => clearScheme());
  function clearScheme() {
    const root = document.documentElement;
    if (root) {
      if (root.style.getPropertyValue('color-scheme') !== 'normal' || root.style.getPropertyPriority('color-scheme') !== 'important')
        root.style.setProperty('color-scheme', 'normal', 'important');
      if (root.style.getPropertyValue('background') !== 'transparent' || root.style.getPropertyPriority('background') !== 'important')
        root.style.setProperty('background', 'transparent', 'important');
    }
    for (const m of document.querySelectorAll('meta[name="color-scheme" i]'))
      if (m.getAttribute('content') !== 'normal') m.setAttribute('content', 'normal');
    const head = document.head;
    if (head && !head.querySelector('style[data-sixm-scheme]')) {
      const st = document.createElement('style');
      st.setAttribute('data-sixm-scheme', '');
      st.textContent = ':root,html{color-scheme:normal!important;background:transparent!important}';
      head.prepend(st);
    }
    if (watched[0] !== root || watched[1] !== head) {
      watched = [root, head];
      scheme.disconnect();
      scheme.observe(document, {childList: true});
      if (root) scheme.observe(root, {childList: true, attributes: true, attributeFilter: ['style']});
      if (head) scheme.observe(head, {childList: true, subtree: true, attributes: true, attributeFilter: ['content', 'name']});
    }
  }
  clearScheme();
  document.addEventListener('DOMContentLoaded', clearScheme, {once: true});
} else if (window.top !== window || location.origin !== origin) return;
// A page focuses its input as it opens, often on the message that opens it,
// which can arrive before the stage hands this frame the keys (until then the
// frame is inert and the call does nothing) or after the stage has tried,
// while the input is still hidden. Keep the last element asked for until it
// has the focus, and try again when the stage says the frame has the keys
// (`focus` on the port), when the window gets the focus, and for a few frames
// after, unless the page or the player has focused something else. And when
// the focus leaves an element with the window and comes straight back (the
// stage focusing the frame again sends this document's focus to its body),
// it returns to that element, if the window's focus comes back within 100 ms
// (the game's log showed 2 ms); a page opened again later starts afresh.
const rawFocus = HTMLElement.prototype.focus;
// Every open starts its own 30 tries; one frame is queued at a time.
let wanted = null, tries = 0, queued = false;
function refocus() {
  const el = wanted, active = document.activeElement;
  if (!el || !el.isConnected || (active && active !== document.body && active !== el)) { wanted = null; tries = 0; return; }
  if (active !== el) rawFocus.call(el, {preventScroll: true});
  if (document.activeElement === el && document.hasFocus()) { wanted = null; tries = 0; return; }
  if (tries > 0 && !queued) { tries--; queued = true; requestAnimationFrame(() => { queued = false; refocus(); }); }
}
function refocusSoon() { if (wanted) { tries = 30; refocus(); } }
let leaving = null, restore = null;
function back() {
  const r = restore, active = document.activeElement; restore = null;
  const el = r && performance.now() - r.at < 100 ? r.el : null;
  if (el && el.isConnected && !wanted && (!active || active === document.body)) rawFocus.call(el, {preventScroll: true});
}
if (framed) {
  HTMLElement.prototype.focus = function (...a) {
    const r = rawFocus.apply(this, a);
    wanted = document.hasFocus() && document.activeElement === this ? null : this;
    return r;
  };
  document.addEventListener('focusout', (e) => {
    leaving = e.relatedTarget ? null : {el: e.target, at: performance.now()};
  }, true);
  window.addEventListener('blur', () => {
    const now = performance.now();
    restore = leaving && now - leaving.at < 50 ? {el: leaving.el, at: now} : null;
    leaving = null;
  });
  window.addEventListener('focus', () => { back(); refocusSoon(); });
}
const rawFetch = window.fetch.bind(window), pending = new Map(); let next = 1;
Object.defineProperty(window, 'GetParentResourceName', {value: () => name});
function settle(id, data) {
  const p = pending.get(id); if (!p) return;
  pending.delete(id);clearTimeout(p.timer);
  p.resolve(new Response(JSON.stringify(data), {status:200,headers:{'Content-Type':'application/json'}}));
}
let toHost;
if (framed) {
  // Messages from SixM wait for the page's load (as a page of its own did),
  // then arrive as the same window message events, after the page's load handlers.
  let port = null, loaded = false;
  const outbox = [], early = [];
  const deliver = (data) => window.dispatchEvent(new MessageEvent('message', {data}));
  const toStage = (m) => { if (port) port.postMessage(m); else outbox.push(m); };
  toHost = (m) => toStage({t: 'call', id: m.id, route: m.route, data: m.data});
  window.addEventListener('message', (e) => {
    // Other windows (sibling pages, the stage) never reach the page's own
    // listeners: only the stage's port handover is taken, here.
    if (!e.isTrusted || e.source === window) return;
    e.stopImmediatePropagation();
    if (e.source !== window.parent || e.origin !== stageOrigin || e.data?.sixm !== 'port' || e.ports.length !== 1) return;
    port = e.ports[0]; // an earlier port stays open: what was sent on it still arrives
    port.onmessage = ({data: m}) => {
      if (m?.t === 'msg') { if (loaded) deliver(m.data); else early.push(m.data); }
      else if (m?.t === 'reply') settle(m.id, m.data);
      else if (m?.t === 'focus') refocusSoon();
    };
    for (const m of outbox.splice(0)) port.postMessage(m);
  }, true);
  window.addEventListener('load', () => setTimeout(() => {
    loaded = true;
    for (const data of early.splice(0)) deliver(data);
    toStage({t: 'loaded'});
  }, 0));
  window.parent.postMessage({sixm: 'hello'}, stageOrigin);
} else {
  Object.defineProperty(window, '__sixmReply', {value: settle});
  toHost = (m) => window.ipc.postMessage(JSON.stringify(m));
}
function isCallback(method, u) {
  return method === 'POST' && (u.origin === origin || u.origin === 'https://'+name.toLowerCase() || u.origin === 'http://'+name.toLowerCase());
}
window.fetch = async function(input, init) {
  const r = new Request(input,init), u = new URL(r.url);
  if (!isCallback(r.method, u)) return rawFetch(r);
  const route = u.pathname.slice(1);
  if (!/^[a-z0-9_.-]{1,96}$/i.test(route) || route === '.' || route === '..' || u.search || u.hash) throw new TypeError('Invalid NUI callback route');
  if (pending.size >= 64) throw new Error('Too many pending callbacks');
  const body = await r.text();if(new TextEncoder().encode(body).byteLength > 32768) throw new Error('NUI callback too large');
  const data = body ? JSON.parse(body) : {}, id = next++;
  return new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>{pending.delete(id);reject(new Error('NUI callback timed out'));},15000);
    pending.set(id,{resolve,reject,timer});
    try {toHost({id,route,data});}
    catch(error){clearTimeout(timer);pending.delete(id);reject(error);}
  });
};

// jQuery and older pages post with XMLHttpRequest: the same callbacks, over
// the fetch above. Every other request is the browser's own.
const RawXHR = window.XMLHttpRequest;
window.XMLHttpRequest = class XMLHttpRequest extends RawXHR {
  #call = null;
  open(method, url, ...rest) {
    let u = null;
    try { u = new URL(url, location.href); } catch { /* the browser says why */ }
    this.#call = u && isCallback(String(method).toUpperCase(), u) ? {url: u.href, state: 1, status: 0, text: ''} : null;
    if (!this.#call) return super.open(method, url, ...rest);
    this.dispatchEvent(new Event('readystatechange'));
  }
  setRequestHeader(key, value) { if (!this.#call) super.setRequestHeader(key, value); }
  overrideMimeType(type) { if (!this.#call) super.overrideMimeType(type); }
  send(body) {
    const call = this.#call;
    if (!call) return super.send(body);
    const end = (status, text, event) => {
      if (this.#call !== call || call.state === 4) return;
      Object.assign(call, {state: 4, status, text});
      for (const e of ['readystatechange', event, 'loadend']) this.dispatchEvent(new ProgressEvent(e));
    };
    window.fetch(call.url, {method: 'POST', body: body == null ? '' : String(body)})
      .then(async r => end(r.status, await r.text(), 'load')).catch(() => end(0, '', 'error'));
  }
  abort() {
    if (!this.#call) return super.abort();
    this.#call = null;
    this.dispatchEvent(new ProgressEvent('abort'));
  }
  getAllResponseHeaders() { return this.#call ? 'content-type: application/json\r\n' : super.getAllResponseHeaders(); }
  getResponseHeader(key) {
    return this.#call ? (String(key).toLowerCase() === 'content-type' ? 'application/json' : null) : super.getResponseHeader(key);
  }
  get readyState() { return this.#call ? this.#call.state : super.readyState; }
  get status() { return this.#call ? this.#call.status : super.status; }
  get statusText() { return this.#call ? (this.#call.status === 200 ? 'OK' : '') : super.statusText; }
  get responseText() { return this.#call ? this.#call.text : super.responseText; }
  get responseURL() { return this.#call ? this.#call.url : super.responseURL; }
  get response() {
    if (!this.#call) return super.response;
    if (this.responseType !== 'json') return this.#call.text;
    try { return JSON.parse(this.#call.text); } catch { return null; }
  }
};

  // Controller actions arrive only from the focused SixM pane. This helper
  // never requests focus or sends a network callback on its own.
  const directions={up:[0,-1],down:[0,1],left:[-1,0],right:[1,0]};
  const clamp=(n,max)=>Math.max(0,Math.min(n,max));
  let keymap=[];
  window.addEventListener('message',({data})=>{
    if(data?.type==='sixm-keymap'&&Array.isArray(data.rows))keymap=data.rows;
  });
  window.addEventListener('keydown',e=>{
    if(e.defaultPrevented||e.isComposing||e.ctrlKey||e.altKey||e.metaKey||!keymap.length)return;
    if(document.querySelector('#rebinds:not([hidden]),[role=dialog]:not([hidden])'))return;
    const k=e.key.toUpperCase(), target=e.target;
    // Leave ordinary typing and accessibility keys alone in a field.
    if(target?.matches?.('textarea,input,[contenteditable]')&&(e.key.length===1||['ENTER','ESCAPE','BACKSPACE','TAB'].includes(k)))return;
    if(k==='ESCAPE')return; // always available to close a stuck UI
    const alias=keymap.find(r=>r.key===k&&r.key!==r.default);
    const disabled=keymap.some(r=>r.default===k&&r.key!==r.default);
    if(!alias&&!disabled)return;
    e.preventDefault();e.stopImmediatePropagation();
    if(alias&&(!e.repeat||directions[alias.action]))window.dispatchEvent(new MessageEvent('message',{data:{
      type:'sixm-controller',action:alias.action,input:'keyboard'
    }}));
  },true);

  const controls='button,input:not([type=hidden]),select,textarea,[data-pad-focus]';
  const visible=el=>!!el&&!el.disabled&&!el.closest('[hidden],[inert]')&&el.getClientRects().length>0;
  const focus=el=>{el?.focus({preventScroll:true});el?.scrollIntoView({block:'nearest',inline:'nearest'});};
  const padMode=()=>{document.documentElement.dataset.sixmInput='pad';};
  for(const type of ['keydown','pointerdown']){
    window.addEventListener(type,()=>{delete document.documentElement.dataset.sixmInput;},true);
  }
  const field=el=>el?.matches('textarea,input:not([type]),input[type=text],input[type=search]');
  const center=el=>{const r=el.getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2];};
  function change(el,dir){
    let i=el.selectedIndex;
    for(let j=i+dir;j>=0&&j<el.options.length;j+=dir){
      if(!el.options[j].disabled&&!el.options[j].parentElement?.disabled){el.selectedIndex=j;el.dispatchEvent(new Event('change',{bubbles:true}));return;}
    }
  }
  function move(root,action,active,fallback){
    const nodes=[...root.querySelectorAll(controls)].filter(visible);
    if(!nodes.includes(active)){
      active=nodes.includes(fallback)?fallback:nodes[0];
      if(!active)return;
      focus(active);
    }
    const [dx,dy]=directions[action],[x,y]=center(active);
    let best=null,score=Infinity;
    for(const el of nodes){
      if(el===active)continue;
      const [nx,ny]=center(el),a=nx-x,b=ny-y,forward=a*dx+b*dy,side=Math.abs(a*dy-b*dx);
      if(forward<3||side>forward*3+50)continue;
      const value=forward+side*2.7;
      if(value<score){best=el;score=value;}
    }
    focus(best);
  }
  let keyboard=null;
  function dismiss(commit=false,restore=true){
    if(!keyboard)return;
    const k=keyboard;keyboard=null;k.overlay.remove();
    if(!restore||!visible(k.field))return;
    if(commit){
      k.field.value=k.draft;
      k.field.dispatchEvent(new Event('input',{bubbles:true}));
    }
    focus(k.field);
    if(commit&&k.field.setSelectionRange&&k.field.type!=='number'){
      k.field.setSelectionRange(k.field.value.length,k.field.value.length);
    }
    if(commit)k.done?.();
  }
  function openKeyboard(target,{done,nameOnly=false}={}){
    if(!field(target)||!visible(target)||target.readOnly)return false;
    if(keyboard)dismiss(false,false);
    const overlay=document.createElement('div'),style=overlay.style;
    Object.assign(style,{position:'fixed',inset:'0',zIndex:'2147483647',display:'grid',placeItems:'center',
      background:'#100b16cf',color:'#fff1e8',font:'15px system-ui'});
    overlay.setAttribute('role','dialog');overlay.setAttribute('aria-modal','true');overlay.setAttribute('aria-label','Controller keyboard');
    const board=document.createElement('section');
    Object.assign(board.style,{width:'min(590px,90vw)',background:'#231727',padding:'16px',border:'1px solid #ef9b8e',borderRadius:'10px',boxShadow:'0 12px 44px #000a'});
    const title=document.createElement('strong');title.textContent='Controller keyboard';
    const preview=document.createElement('p');Object.assign(preview.style,{minHeight:'1.6em',whiteSpace:'pre-wrap',overflowWrap:'anywhere',maxHeight:'3.4em',overflow:'auto'});
    preview.setAttribute('aria-live','polite');
    const grid=document.createElement('div');Object.assign(grid.style,{display:'grid',gridTemplateColumns:'repeat(10,minmax(0,1fr))',gap:'5px'});
    const hint=document.createElement('small');hint.textContent='D-pad / stick: move   A: select   X: delete   Y: shift   B: cancel';
    board.append(title,preview,grid,hint);overlay.append(board);document.body.append(overlay);
    const k={field:target,overlay,done,draft:target.value,shift:!!nameOnly,row:0,col:0,rows:[]};keyboard=k;
    const points=Number(target.dataset.codepoints);
    const limit=target.maxLength>=0?target.maxLength:200;
    function render(){
      if(keyboard!==k)return;
      const letters=k.shift?'QWERTYUIOPASDFGHJKLZXCVBNM':'qwertyuiopasdfghjklzxcvbnm';
      k.rows=[
        [...'1234567890'],[...letters.slice(0,10)],[...letters.slice(10,19),'-'],
        [...letters.slice(19),'_',...(nameOnly?[]:['/','.'])],
        ...(nameOnly?[]:[['!','?',',',':','@','#','+','=','(',')']]),
        ['Shift','Space','Delete','Done','Cancel'],
      ];
      preview.textContent=k.draft||' ';
      grid.replaceChildren();
      k.rows.forEach((row,r)=>row.forEach((key,c)=>{
        const b=document.createElement('button');b.type='button';b.textContent=key;
        Object.assign(b.style,{gridColumn:r===k.rows.length-1?'span 2':String(c+1),gridRow:String(r+1),minHeight:'34px',
          padding:'3px',minWidth:'0',background:r===k.row&&c===k.col?'#ffb699':'#49334d',
          color:r===k.row&&c===k.col?'#241526':'#fff1e8',border:'1px solid #986e8d',borderRadius:'5px',font:'inherit'});
        b.onclick=()=>{k.row=r;k.col=c;choose(key);};grid.append(b);
      }));
      grid.children[k.rows.slice(0,k.row).reduce((n,r)=>n+r.length,0)+k.col]?.focus({preventScroll:true});
    }
    function choose(key){
      if(key==='Done'){dismiss(true);return;}
      if(key==='Cancel'){dismiss();return;}
      if(key==='Delete')k.draft=[...k.draft].slice(0,-1).join('');
      else if(key==='Shift')k.shift=!k.shift;
      else {
        const add=key==='Space'?' ':key;
        if(points>0?[...k.draft+add].length<=points:k.draft.length+add.length<=limit)k.draft+=add;
      }
      render();
    }
    k.handle=action=>{
      if(action==='back'){dismiss();return;}
      if(action==='secondary'){choose('Delete');return;}
      if(action==='tertiary'){choose('Shift');return;}
      if(action==='accept'){choose(k.rows[k.row][k.col]);return;}
      const [dx,dy]=directions[action]??[0,0];
      k.row=clamp(k.row+dy,k.rows.length-1);
      k.col=clamp(k.col+dx,k.rows[k.row].length-1);
      render();
    };
    overlay.addEventListener('keydown',e=>{
      if(e.key==='Escape'||e.key.startsWith('Arrow')){e.stopPropagation();e.preventDefault();
        k.handle(e.key==='Escape'?'back':e.key.slice(5).toLowerCase());}
    });
    render();
    return true;
  }
  // Route each input to exactly one surface. The controls editor is nested
  // inside the directory; allowing both listeners to run made A/B ambiguous.
  const bindings=new Set();
  let picker=null;
  function closePicker(commit=false,restore=true){
    if(!picker)return;
    const p=picker;picker=null;p.overlay.remove();
    if(!restore||!visible(p.field))return;
    focus(p.field);
    if(commit&&p.choices[p.index]!==p.field.selectedIndex){
      p.field.selectedIndex=p.choices[p.index];
      p.field.dispatchEvent(new Event('change',{bubbles:true}));
    }
  }
  function openPicker(field){
    const choices=[...field.options].map((o,i)=>({o,i}))
      .filter(({o})=>!o.disabled&&!o.parentElement?.disabled).map(({i})=>i);
    if(!choices.length)return;
    const overlay=document.createElement('div'),sheet=document.createElement('section');
    overlay.setAttribute('role','dialog');overlay.setAttribute('aria-modal','true');
    overlay.setAttribute('aria-label',field.getAttribute('aria-label')||'Choose an option');
    Object.assign(overlay.style,{position:'fixed',inset:'0',zIndex:'2147483647',display:'grid',
      placeItems:'center',background:'#100b16cf',font:'15px system-ui',color:'#fff1e8'});
    Object.assign(sheet.style,{width:'min(420px,90vw)',background:'#231727',padding:'14px',
      border:'1px solid #ef9b8e',borderRadius:'10px',boxShadow:'0 12px 44px #000a'});
    const title=document.createElement('strong');title.textContent=overlay.getAttribute('aria-label');
    const list=document.createElement('div');
    Object.assign(list.style,{display:'grid',gap:'3px',maxHeight:'min(54vh,380px)',overflowY:'auto',margin:'10px 0'});
    const help=document.createElement('small');help.textContent='Click one, or D-pad / stick: move   A: confirm   B: cancel';
    sheet.append(title,list,help);overlay.append(sheet);document.body.append(overlay);
    const p={field,overlay,choices,index:Math.max(0,choices.indexOf(field.selectedIndex)),handle:null};
    picker=p;
    function setIndex(n){
      p.index=clamp(n,choices.length-1);
      for(let i=0;i<list.children.length;i++){
        const el=list.children[i], current=i===p.index;
        el.style.background=current?'#ffb699':'#49334d';el.style.color=current?'#241526':'#fff1e8';
      }
      focus(list.children[p.index]);
    }
    for(const [i,j] of choices.entries()){
      const b=document.createElement('button');b.type='button';b.textContent=field.options[j].label;
      Object.assign(b.style,{border:'1px solid #986e8d',borderRadius:'5px',textAlign:'left',minHeight:'32px',padding:'5px 9px'});
      b.onclick=()=>{p.index=i;closePicker(true);};list.append(b);
    }
    p.handle=action=>{
      if(action==='back'){closePicker();return;}
      if(action==='accept'){closePicker(true);return;}
      if(directions[action])setIndex(p.index+(action==='up'||action==='left'?-1:1));
    };
    overlay.addEventListener('keydown',e=>{
      if(e.key==='Escape'||e.key.startsWith('Arrow')){
        e.stopPropagation();e.preventDefault();p.handle(e.key==='Escape'?'back':e.key.slice(5).toLowerCase());
      }
    });
    // Beside the list: nothing is chosen.
    overlay.addEventListener('mousedown',e=>{if(e.target===overlay){e.preventDefault();closePicker();}});
    setIndex(p.index);
  }
  function bind(root,options={}){
    const entry={root,options};bindings.add(entry);
    return ()=>bindings.delete(entry);
  }
  window.addEventListener('message',({data})=>{
    if(data?.type!=='sixm-controller'||!(directions[data.action]||['accept','back','secondary','tertiary','page_up','page_down'].includes(data.action)))return;
    if(keyboard){if(visible(keyboard.field))keyboard.handle(data.action);else dismiss(false,false);return;}
    if(picker){if(visible(picker.field))picker.handle(data.action);else closePicker(false,false);return;}
    const active=document.activeElement;
    let target=null;
    for(const entry of bindings){
      if(!visible(entry.root))continue;
      if(!target||target.root.contains(entry.root)||(!entry.root.contains(target.root)&&entry.root.contains(active)))target=entry;
    }
    if(!target)return;
    const {root,options}=target,action=data.action;
    if(data.input!=='keyboard')padMode();
    if(options.handle?.(action,active,data.input))return;
    if(action==='back'){options.back?.();return;}
    const first=options.preferred?.();
    if(action==='accept'){
      const el=root.contains(active)&&visible(active)&&active.matches(controls)
        ?active:visible(first)?first:[...root.querySelectorAll(controls)].find(visible);
      if(!el)return;
      if(field(el))openKeyboard(el,options.keyboard?.(el));
      else if(el.matches('select'))openPicker(el);
      else {focus(el);el.click();}
    } else if(directions[action]){
      if(root.contains(active)&&active?.matches('select')&&(action==='left'||action==='right'))change(active,action==='right'?1:-1);
      else move(root,action,active,first);
    }
  });
  Object.defineProperty(window,'SixMPad',{value:Object.freeze({bind,openKeyboard,pick(el){if(!picker&&el?.matches('select')&&visible(el))openPicker(el);},dismiss(commit=false,restore=true){
    if(picker)closePicker(commit,restore);else dismiss(commit,restore);
  }})});
})();