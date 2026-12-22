// Isolated-world selection reader for sandboxed HTML artifacts.
// Preserves raw `String(sel)` (with `\n` and `\t`) in `text` for Ctrl+C / popover Copy, while
// computing the walked DOM `quote` and exact `occurrence` for mark anchoring (handling `<br>`,
// `text-transform`, and hidden nodes). Never reads focused password fields.
(() => {
  const a = document.activeElement;
  if (a && String(a.type || '').toLowerCase() === 'password') return '';
  const clicked = window.__sageClickedMarkId || null;
  window.__sageClickedMarkId = null;
  const sel = window.getSelection ? window.getSelection() : null;
  const rawText = sel ? String(sel).slice(0, 4000) : '';
  let quote = rawText.trim();
  let occurrence = 0;
  if (sel && !sel.isCollapsed && sel.rangeCount > 0 && document.body) {
    const range = sel.getRangeAt(0);
    __WALK__
    const { norm, runs } = walk(document.body);
    let s0 = -1;
    let s1 = -1;
    for (const r of runs) {
      let c0;
      let c1;
      try {
        c0 = range.comparePoint(r.n, 0);
        c1 = range.comparePoint(r.n, r.n.data.length);
      } catch (_) {
        continue;
      }
      if (c1 < 0) continue;
      if (c0 > 0) break;
      const a0 = range.startContainer === r.n ? rawToNorm(r, range.startOffset) : r.ns;
      const b0 = range.endContainer === r.n ? rawToNorm(r, range.endOffset) : r.ne;
      if (b0 > a0) {
        if (s0 < 0) s0 = a0;
        s1 = b0;
      }
    }
    if (s0 >= 0 && s1 > s0) {
      const walked = norm.slice(s0, s1).trim().slice(0, 4000);
      if (walked) {
        quote = walked;
        let pos = 0;
        while ((pos = norm.indexOf(walked, pos)) !== -1 && pos < s0) {
          occurrence++;
          pos += walked.length;
        }
      }
    }
  }
  return JSON.stringify({
    text: rawText,
    quote,
    occurrence,
    clicked_mark_id: clicked,
  });
})()
