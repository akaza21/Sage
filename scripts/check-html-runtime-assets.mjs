import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const assetsRs = fs.readFileSync(
  path.join(root, 'apps/sage-gpui/src/mermaid/viewers/html_runtime_assets.rs'),
  'utf8',
);
const preactSrc = fs.readFileSync(
  path.join(root, 'apps/sage-gpui/src/mermaid/viewers/preact-htm.min.js'),
  'utf8',
);
const bridgeSrc = fs.readFileSync(
  path.join(root, 'apps/sage-gpui/src/browser/sandbox_bridge.js'),
  'utf8',
);
const schemaRs = fs.readFileSync(
  path.join(root, 'crates/sage-acp-core/src/artifacts/schema.rs'),
  'utf8',
);

const extractRaw = (name) => {
  const marker = `const ${name}: &str = r#"`;
  const start = assetsRs.indexOf(marker);
  if (start < 0) throw new Error(`missing ${name}`);
  const bodyStart = start + marker.length;
  const end = assetsRs.indexOf('"#;', bodyStart);
  if (end < 0) throw new Error(`unclosed ${name}`);
  return assetsRs.slice(bodyStart, end);
};

const chartsSrc = extractRaw('SAGE_CHARTS_JS');
const cssSrc = extractRaw('SAGE_UI_CSS');
const totalBytes = Buffer.byteLength(preactSrc) + Buffer.byteLength(chartsSrc) + Buffer.byteLength(cssSrc);
if (totalBytes > 96 * 1024) throw new Error(`runtime exceeds 96 KiB: ${totalBytes}`);

const toCssProp = (k) => k.replace(/[A-Z]/g, (m) => `-${m.toLowerCase()}`);

class DomNode {
  constructor(nodeType, tagName, ns = null) {
    this.nodeType = nodeType;
    this.tagName = tagName;
    this.localName = tagName.toLowerCase();
    this.nodeName = tagName;
    this.namespaceURI = ns;
    this.childNodes = [];
    this.parentNode = null;
    this.attrs = {};
    this.style = {
      cssText: '',
      setProperty(k, v) { this[k] = v == null ? '' : String(v); },
      removeProperty(k) { delete this[k]; },
    };
    this.listeners = {};
    this.data = '';
    this.checked = false;
    this.disabled = false;
    this.clientWidth = 400;
    this.clientHeight = 200;
    this.ownerDocument = null;
    this._inner = '';
  }
  get firstChild() { return this.childNodes[0] || null; }
  get lastChild() { return this.childNodes[this.childNodes.length - 1] || null; }
  get nextSibling() {
    if (!this.parentNode) return null;
    const i = this.parentNode.childNodes.indexOf(this);
    return i >= 0 ? this.parentNode.childNodes[i + 1] || null : null;
  }
  get previousSibling() {
    if (!this.parentNode) return null;
    const i = this.parentNode.childNodes.indexOf(this);
    return i > 0 ? this.parentNode.childNodes[i - 1] : null;
  }
  get textContent() {
    return this.nodeType === 3
      ? this.data
      : this._inner || this.childNodes.map((c) => c.textContent).join('');
  }
  set textContent(v) {
    this._inner = '';
    this.childNodes.forEach((c) => { c.parentNode = null; });
    this.childNodes = [];
    if (v !== '' && v != null) this.appendChild(this.ownerDocument.createTextNode(String(v)));
  }
  get innerHTML() { return this._inner; }
  set innerHTML(v) {
    this.childNodes.forEach((c) => { c.parentNode = null; });
    this.childNodes = [];
    this._inner = String(v ?? '');
  }
  get nodeValue() { return this.nodeType === 3 ? this.data : null; }
  set nodeValue(v) { if (this.nodeType === 3) this.data = String(v ?? ''); }
  get value() {
    if (this._val !== undefined) return this._val;
    if (this.tagName === 'SELECT') {
      const opt = this.childNodes.find((c) => c.tagName === 'OPTION');
      return opt ? (opt.attrs.value ?? opt.textContent) : '';
    }
    return '';
  }
  set value(v) {
    if (this.tagName === 'SELECT') {
      const match = this.childNodes.some((c) => c.tagName === 'OPTION' && (c.attrs.value ?? c.textContent) === String(v));
      this._val = match ? String(v) : (this.childNodes[0] ? (this.childNodes[0].attrs.value ?? this.childNodes[0].textContent) : '');
    } else {
      this._val = String(v ?? '');
    }
  }
  contains(target) {
    let cur = target;
    while (cur) {
      if (cur === this) return true;
      cur = cur.parentNode;
    }
    return false;
  }
  appendChild(child) {
    if (child.nodeType === 11) {
      const kids = [...child.childNodes];
      child.childNodes = [];
      for (const k of kids) this.appendChild(k);
      return child;
    }
    if (child.parentNode) child.parentNode.removeChild(child);
    child.parentNode = this;
    this.childNodes.push(child);
    return child;
  }
  insertBefore(child, ref) {
    if (!ref) return this.appendChild(child);
    if (child.parentNode) child.parentNode.removeChild(child);
    const i = this.childNodes.indexOf(ref);
    child.parentNode = this;
    if (i < 0) this.childNodes.push(child);
    else this.childNodes.splice(i, 0, child);
    return child;
  }
  replaceChild(next, old) {
    const i = this.childNodes.indexOf(old);
    if (i >= 0) {
      if (next.parentNode) next.parentNode.removeChild(next);
      old.parentNode = null;
      next.parentNode = this;
      this.childNodes[i] = next;
    }
    return old;
  }
  removeChild(child) {
    const i = this.childNodes.indexOf(child);
    if (i >= 0) {
      this.childNodes.splice(i, 1);
      child.parentNode = null;
    }
    return child;
  }
  remove() { if (this.parentNode) this.parentNode.removeChild(this); }
  setAttribute(k, v) {
    this.attrs[k] = String(v);
    if (k === 'value') this.value = String(v);
    if (k === 'checked') this.checked = true;
    if (k === 'disabled') this.disabled = true;
    if (k === 'style') {
      this.style.cssText = String(v);
      for (const part of String(v).split(';')) {
        const [pk, pv] = part.split(':');
        if (pk && pv !== undefined) this.style[pk.trim()] = pv.trim();
      }
    }
  }
  getAttribute(k) { return k in this.attrs ? this.attrs[k] : null; }
  removeAttribute(k) {
    delete this.attrs[k];
    if (k === 'checked') this.checked = false;
    if (k === 'disabled') this.disabled = false;
  }
  setAttributeNS(_, k, v) { this.setAttribute(k, v); }
  addEventListener(e, fn) { (this.listeners[e] = this.listeners[e] || []).push(fn); }
  removeEventListener(e, fn) {
    if (this.listeners[e]) this.listeners[e] = this.listeners[e].filter((f) => f !== fn);
  }
  dispatch(e, ev = {}) {
    for (const fn of this.listeners[e] || []) fn({ type: e, target: this, currentTarget: this, ...ev });
  }
  querySelector(sel) {
    if (sel === 'canvas[data-sage-chart]') {
      return this.childNodes.find((c) => c.tagName === 'CANVAS' && c.attrs['data-sage-chart']) || null;
    }
    return null;
  }
  getContext() {
    return {
      setTransform() {}, clearRect() {}, beginPath() {}, moveTo() {}, lineTo() {},
      stroke() {}, fill() {}, rect() {}, roundRect() {}, fillText() {}, fillRect() {},
      arc() {}, save() {}, restore() {}, closePath() {},
    };
  }
}

const makeDoc = () => {
  const doc = {
    nodeType: 9,
    createElement: (t) => { const n = new DomNode(1, t.toUpperCase()); n.ownerDocument = doc; return n; },
    createElementNS: (ns, t) => { const n = new DomNode(1, t.toUpperCase(), ns); n.ownerDocument = doc; return n; },
    createTextNode: (t) => { const n = new DomNode(3, '#text'); n.data = String(t); n.ownerDocument = doc; return n; },
    createDocumentFragment: () => { const n = new DomNode(11, '#frag'); n.ownerDocument = doc; return n; },
    getElementById: () => null,
  };
  doc.documentElement = doc.createElement('html');
  return doc;
};

const posted = [];
const document = makeDoc();
const ctx = {
  console, Math, Number, String, Boolean, Array, Object, Map, Set, Symbol, Error, RegExp, JSON,
  Promise, queueMicrotask, setTimeout, clearTimeout,
  requestAnimationFrame: (cb) => setTimeout(cb, 0),
  cancelAnimationFrame: (id) => clearTimeout(id),
  devicePixelRatio: 1,
  getComputedStyle: () => ({ getPropertyValue: () => '' }),
  matchMedia: () => ({ matches: false, addEventListener() {} }),
  __sage_host_post: (s) => posted.push(JSON.parse(s)),
  addEventListener: () => {},
  postMessage: () => {},
  document,
  Text: DomNode,
};
ctx.window = ctx;
ctx.self = ctx;
ctx.globalThis = ctx;

vm.runInNewContext(preactSrc, ctx);
vm.runInNewContext(chartsSrc, ctx);
vm.runInNewContext(bridgeSrc, ctx);

const flush = () => new Promise((r) => setTimeout(r, 25));
const assert = (cond, msg) => { if (!cond) throw new Error(`ASSERT FAILED: ${msg}`); };

const { Preact, html, render, useState, useEffect, useRef, useReducer, createContext, useContext, SageCharts, sage } = ctx;
assert(Preact && typeof Preact.h === 'function' && typeof Preact.html === 'function', 'window.Preact exposed');

const root1 = document.createElement('div');
let inc1;
let fx1 = 0;
const ChartApp = () => {
  const [n, setN] = useState(0);
  const r = useRef(null);
  inc1 = () => setN((x) => x + 1);
  useEffect(() => { fx1++; SageCharts.bar(r.current, { labels: ['A'], values: [1] }); }, []);
  return html`<div><span>${n}</span><div ref=${r}></div></div>`;
};
render(html`<${ChartApp}/>`, root1);
await flush();
const chartBox1 = root1.childNodes[0].childNodes[1];
const cv1a = chartBox1.querySelector('canvas[data-sage-chart]');
assert(cv1a && fx1 === 1, 'chart created once in useEffect([], [])');
inc1();
await flush();
assert(chartBox1.querySelector('canvas[data-sage-chart]') === cv1a && fx1 === 1, 'chart survives setState');

const root2 = document.createElement('div');
let setView2;
let ref2;
const SwitchChart = () => {
  const [view, setView] = useState('bar');
  setView2 = setView;
  ref2 = useRef(null);
  useEffect(() => {
    assert(ref2.current !== null, `ref.current non-null for ${view}`);
    SageCharts[view](ref2.current, { labels: ['A', 'B'], values: [2, 4] });
  }, [view]);
  return html`<div key=${view} ref=${ref2}></div>`;
};
render(html`<${SwitchChart}/>`, root2);
await flush();
assert(ref2.current !== null && ref2.current.querySelector('canvas[data-sage-chart]'), 'initial keyed bar chart');
setView2('line');
await flush();
assert(ref2.current !== null && ref2.current.querySelector('canvas[data-sage-chart]'), 'keyed switch bar -> line keeps ref and canvas');

const root3 = document.createElement('div');
const rowClicks = {};
let removeA;
const Row = ({ id }) => {
  const [c, setC] = useState(0);
  rowClicks[id] = () => setC((x) => x + 1);
  return html`<div data-row=${id}><span>${id}:${c}</span><input data-inp=${id}/></div>`;
};
const ListApp = () => {
  const [ids, setIds] = useState(['a', 'b', 'c']);
  removeA = () => setIds(['b', 'c']);
  return html`<div>${ids.map((id) => html`<${Row} key=${id} id=${id}/>`)}</div>`;
};
render(html`<${ListApp}/>`, root3);
await flush();
const bInput = root3.childNodes[0].childNodes[1].childNodes[1];
bInput.value = 'keep-b';
rowClicks.b();
await flush();
removeA();
await flush();
assert(root3.childNodes[0].childNodes[0].childNodes[0].textContent === 'b:1', 'row b kept counter 1 after removing a');
assert(root3.childNodes[0].childNodes[1].childNodes[0].textContent === 'c:0', 'row c kept counter 0 after removing a');
assert(root3.childNodes[0].childNodes[0].childNodes[1].value === 'keep-b', 'row b kept typed text');
assert(root3.childNodes[0].childNodes[1].childNodes[1].value === '', 'row c kept empty input');

const root4 = document.createElement('div');
let addRow4;
let incAfter4;
const Counter = () => {
  const [n, setN] = useState(0);
  incAfter4 = () => setN((x) => x + 1);
  return html`<b>after:${n}</b>`;
};
const ListPlusCounter = () => {
  const [rows, setRows] = useState(['x']);
  addRow4 = () => setRows(['x', 'y']);
  return html`<div>${rows.map((r) => html`<em key=${r}>${r}</em>`)}<${Counter}/></div>`;
};
render(html`<${ListPlusCounter}/>`, root4);
await flush();
incAfter4();
await flush();
addRow4();
await flush();
assert(root4.childNodes[0].lastChild.textContent === 'after:1', 'component after keyed list did not reset');

const root5 = document.createElement('div');
let setUnkeyed5;
const UnkeyedBeforeInput = () => {
  const [rows, setRows] = useState(['one']);
  setUnkeyed5 = setRows;
  return html`<div>${rows.map((r) => html`<span>${r}</span>`)}<input/></div>`;
};
render(html`<${UnkeyedBeforeInput}/>`, root5);
await flush();
const inp5 = root5.childNodes[0].lastChild;
inp5.value = 'still-here';
setUnkeyed5(['one', 'two']);
await flush();
assert(root5.childNodes[0].lastChild.value === 'still-here', 'input after unkeyed list keeps text');

const root6 = document.createElement('div');
const Ctx = createContext('def');
const Kid = () => html`<i>${useContext(Ctx)}</i>`;
const CtxApp = () => html`<${Ctx.Provider} value=${'dark'}><div><${Kid}/></div></${Ctx.Provider}>`;
render(html`<${CtxApp}/>`, root6);
await flush();
assert(root6.textContent === 'dark', `useContext inside normal div got ${root6.textContent}`);

const root7 = document.createElement('div');
render(
  html`<div style=${{ width: 100 }} dangerouslySetInnerHTML=${{ __html: '<span>raw</span>' }}></div><input disabled/><select value=${'b'}><option value="a">a</option><option value="b">b</option></select><span>${'a'} ${'b'}</span>`,
  root7,
);
await flush();
assert(root7.childNodes[0].innerHTML === '<span>raw</span>', 'dangerouslySetInnerHTML rendered');
assert(root7.childNodes[0].style[toCssProp('width')] === '100px' || root7.childNodes[0].style.width === '100px', `style width set, got ${JSON.stringify(root7.childNodes[0].style)}`);
assert(root7.childNodes[1].disabled === true, 'input disabled set');
assert(root7.childNodes[2].value === 'b', `select value is b, got ${root7.childNodes[2].value}`);
assert(root7.childNodes[3].textContent === 'a b', `inline space preserved, got ${JSON.stringify(root7.childNodes[3].textContent)}`);

const root8 = document.createElement('div');
const origGet = document.getElementById;
document.getElementById = () => root8;
const sm = schemaRs.match(/<script>(const App=.*?)<\/script>/);
assert(sm, 'schema.rs example snippet present');
vm.runInNewContext(sm[1].replace(/\\"/g, '"').replace(/\\'/g, "'"), ctx);
document.getElementById = origGet;
await flush();
assert(root8.childNodes[0].childNodes[0].textContent === '1', 'schema snippet kpi=1');
assert(root8.childNodes[0].childNodes[2].querySelector('canvas[data-sage-chart]'), 'schema snippet canvas=1');

assert(sage.reportHeight === undefined, 'reportHeight removed');
const emojiText = 'a'.repeat(999) + '\u{1F600}' + 'tail';
assert(sage.stagePrompt(emojiText) === true, 'stagePrompt accepts emoji boundary text');
const sent = posted[posted.length - 1].text;
assert(Array.from(sent).length === 1000 && !/[\uD800-\uDBFF](?![\uDC00-\uDFFF])/.test(sent), 'no lone surrogate at 1000 code-point cut');

console.log(`check-html-runtime-assets: passed (${totalBytes} B total: preact=${Buffer.byteLength(preactSrc)}, charts=${Buffer.byteLength(chartsSrc)}, css=${Buffer.byteLength(cssSrc)}, bridge=${Buffer.byteLength(bridgeSrc)})`);
