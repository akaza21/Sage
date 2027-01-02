// Shared O(nodes) bounded visible-text walker for HTML artifact selection & persistent marks.
// Emits a space at `<br>` and block transitions, skips hidden/internal subtrees, and stops at
// MAX_CH characters so pathological script-generated DOMs fail closed.
const MAX_CH = 262144;
const BLK = /^(P|DIV|LI|TR|TD|TH|H[1-6]|BLOCKQUOTE|PRE|SECTION|ARTICLE|HEADER|FOOTER|MAIN|ASIDE|DT|DD|FIGCAPTION|CAPTION|BODY)$/;
const SKIP = /^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|TEXTAREA|TITLE)$/;

const closestBlock = (node) => {
  let el = node.parentElement;
  while (el && !BLK.test(el.tagName)) el = el.parentElement;
  return el || document.body;
};

const walk = (root) => {
  let norm = '';
  let prev = null;
  let ws = true;
  let scanned = 0;
  const runs = [];
  const tw = document.createTreeWalker(
    root,
    NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT,
    {
      acceptNode(n) {
        if (n.nodeType === 1) {
          if (SKIP.test(n.tagName) || n.getAttribute('data-sage-internal') === '1' || n.hidden) {
            return NodeFilter.FILTER_REJECT;
          }
          if (getComputedStyle(n).display === 'none') return NodeFilter.FILTER_REJECT;
          return n.tagName === 'BR' ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
        }
        const p = n.parentElement;
        if (p) {
          const vis = getComputedStyle(p).visibility;
          if (vis === 'hidden' || vis === 'collapse') return NodeFilter.FILTER_REJECT;
        }
        return NodeFilter.FILTER_ACCEPT;
      },
    },
  );
  let n;
  while ((n = tw.nextNode())) {
    if (n.nodeType === 1) {
      if (norm.length && !ws) {
        norm += ' ';
        ws = true;
      }
      continue;
    }
    if (scanned >= MAX_CH) break;
    const blk = closestBlock(n);
    if (prev && blk !== prev && norm.length && !ws) {
      norm += ' ';
      ws = true;
    }
    prev = blk;
    const s = n.data;
    const leadWs = ws;
    const ns = norm.length;
    const lim = Math.min(s.length, MAX_CH - scanned);
    scanned += lim;
    for (let i = 0; i < lim; i++) {
      if (/\s/.test(s[i])) {
        if (!ws) {
          norm += ' ';
          ws = true;
        }
      } else {
        norm += s[i];
        ws = false;
      }
    }
    if (norm.length > ns) runs.push({ n, ns, ne: norm.length, leadWs });
  }
  if (ws && norm.length) {
    norm = norm.slice(0, -1);
    if (runs.length && runs[runs.length - 1].ne > norm.length) {
      runs[runs.length - 1].ne = norm.length;
      if (runs[runs.length - 1].ne <= runs[runs.length - 1].ns) runs.pop();
    }
  }
  return { norm, runs };
};

const rawToNorm = (run, off) => {
  let ws = run.leadWs;
  let k = run.ns;
  const s = run.n.data;
  const lim = Math.min(off, s.length);
  for (let i = 0; i < lim; i++) {
    if (/\s/.test(s[i])) {
      if (!ws) {
        k++;
        ws = true;
      }
    } else {
      k++;
      ws = false;
    }
  }
  return Math.min(k, run.ne);
};

const normToRaw = (run, tStart, tEnd) => {
  let ws = run.leadWs;
  let k = run.ns;
  let rs = -1;
  let re = -1;
  const s = run.n.data;
  for (let i = 0; i < s.length; i++) {
    const isW = /\s/.test(s[i]);
    if (isW && ws) continue;
    if (k === tStart && rs < 0) rs = i;
    if (k === tEnd - 1) {
      re = i + 1;
      break;
    }
    k++;
    ws = isW;
  }
  return [rs, re];
};
