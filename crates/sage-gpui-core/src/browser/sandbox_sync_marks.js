// Isolated-world persistent Blue annotation mark painter & MutationObserver for HTML artifacts.
// Uses only `createElement('mark')`, `splitText`, and `textContent` (zero `innerHTML`).
// Skips re-wrapping when every expected mark is still connected with intact text (preserving
// open hover cards and page text nodes during unrelated DOM ticks), and enforces a sliding-window
// rate limit (16 re-wraps per 10s) rather than a permanent lifetime cap.
(() => {
  if (!document.body) return 0;
  __WALK__
  const marks = __MARKS_JSON__;
  const mapById = new Map();
  for (const m of marks) mapById.set(m.id, m);
  window.__sageMarksMap = mapById;
  window.__sageMarksList = marks;
  window.__sageObsTimes = [];
  clearTimeout(window.__sageObsTimer);
  window.__sageObsTimer = null;

  const allClaimedIntact = () => {
    const claimed = window.__sageClaimed || [];
    for (const c of claimed) {
      if (!c.els.length) return false;
      for (let i = 0; i < c.els.length; i++) {
        if (!c.els[i].isConnected || c.els[i].textContent !== c.texts[i]) return false;
      }
    }
    return true;
  };

  const needsReapply = (allowWalk) => {
    const list = window.__sageMarksList || [];
    if (!list.length) return false;
    if (!allClaimedIntact()) return true;
    const unclaimed = window.__sageUnclaimed || [];
    if (!unclaimed.length) return false;
    if (!allowWalk) return true;
    const { norm } = walk(document.body);
    return unclaimed.some((needle) => norm.includes(needle));
  };

  const applyMarks = (clearSel) => {
    if (window.__sageMutating || !document.body) return 0;
    window.__sageMutating = true;
    try {
      document.querySelectorAll('mark[data-sage-mark-id]').forEach((m) => {
        const p = m.parentNode;
        if (!p) return;
        while (m.firstChild) p.insertBefore(m.firstChild, m);
        p.removeChild(m);
        p.normalize();
      });
      const tipOld = document.getElementById('sage-mark-tooltip');
      if (tipOld) tipOld.style.display = 'none';
      window.__sageClaimed = [];
      window.__sageUnclaimed = [];
      const list = window.__sageMarksList || [];
      if (!list.length) {
        if (clearSel) {
          try {
            const s = window.getSelection && window.getSelection();
            if (s) s.removeAllRanges();
          } catch (_) {}
        }
        return 0;
      }
      const { norm, runs } = walk(document.body);
      const claimedRanges = [];
      const slices = [];
      const byId = new Map();
      const unclaimed = [];
      for (const mk of list) {
        const needle = String(mk.quote || '').trim().replace(/\s+/g, ' ');
        if (!needle) continue;
        let found = -1;
        let pos = 0;
        let seen = 0;
        while ((pos = norm.indexOf(needle, pos)) !== -1) {
          if (seen === (mk.occurrence || 0)) {
            found = pos;
            break;
          }
          seen++;
          pos += needle.length;
        }
        if (found < 0) {
          unclaimed.push(needle);
          continue;
        }
        const end = found + needle.length;
        if (claimedRanges.some(([s, e]) => !(end <= s || found >= e))) {
          unclaimed.push(needle);
          continue;
        }
        claimedRanges.push([found, end]);
        const entry = { id: mk.id, els: [], texts: [] };
        byId.set(mk.id, entry);
        for (const r of runs) {
          if (r.ne <= found) continue;
          if (r.ns >= end) break;
          const ts = Math.max(found, r.ns);
          const te = Math.min(end, r.ne);
          const [rs, re] = normToRaw(r, ts, te);
          if (rs >= 0 && re > rs) {
            slices.push({ node: r.n, start: rs, end: re, id: mk.id, ord: ts });
          }
        }
      }
      slices.sort((a, b) => a.ord - b.ord);
      for (let i = slices.length - 1; i >= 0; i--) {
        const sl = slices[i];
        if (!sl.node.parentNode || sl.start >= sl.node.data.length) continue;
        const end = Math.min(sl.end, sl.node.data.length);
        if (end <= sl.start) continue;
        if (end < sl.node.data.length) sl.node.splitText(end);
        const target = sl.start > 0 ? sl.node.splitText(sl.start) : sl.node;
        const el = document.createElement('mark');
        el.setAttribute('data-sage-mark-id', sl.id);
        target.parentNode.insertBefore(el, target);
        el.appendChild(target);
        const entry = byId.get(sl.id);
        if (entry) {
          entry.els.unshift(el);
          entry.texts.unshift(el.textContent || '');
        }
      }
      window.__sageClaimed = Array.from(byId.values());
      window.__sageUnclaimed = unclaimed;
      if (clearSel) {
        try {
          const s = window.getSelection && window.getSelection();
          if (s) s.removeAllRanges();
        } catch (_) {}
      }
      return claimedRanges.length;
    } finally {
      if (window.__sageObs) window.__sageObs.takeRecords();
      window.__sageMutating = false;
    }
  };
  window.__sageApplyMarks = applyMarks;
  window.__sageNeedsReapply = needsReapply;

  if (!window.__sageMarksBound) {
    window.__sageMarksBound = true;
    window.__sageDownPt = null;
    window.__sageClickedMarkId = null;

    const clearHover = () => {
      document.querySelectorAll('mark[data-sage-hover="1"]').forEach((el) => {
        el.removeAttribute('data-sage-hover');
      });
      const t = document.getElementById('sage-mark-tooltip');
      if (t) t.style.display = 'none';
    };

    const ensureTip = () => {
      let t = document.getElementById('sage-mark-tooltip');
      if (!t) {
        t = document.createElement('div');
        t.id = 'sage-mark-tooltip';
        t.setAttribute('data-sage-internal', '1');
        const body = document.createElement('div');
        const meta = document.createElement('div');
        meta.className = 'sage-mt-meta';
        t.appendChild(body);
        t.appendChild(meta);
        document.body.appendChild(t);
      }
      return t;
    };

    document.addEventListener('mouseover', (e) => {
      const mk = e.target && e.target.closest ? e.target.closest('mark[data-sage-mark-id]') : null;
      if (!mk) return;
      const id = mk.getAttribute('data-sage-mark-id');
      const info = window.__sageMarksMap && window.__sageMarksMap.get(id);
      if (!info) return;
      clearHover();
      document.querySelectorAll('mark[data-sage-mark-id]').forEach((el) => {
        if (el.getAttribute('data-sage-mark-id') === id) el.setAttribute('data-sage-hover', '1');
      });
      const tip = ensureTip();
      tip.firstChild.textContent = info.comment;
      tip.lastChild.textContent = info.meta + ' · Click to edit or resolve';
      tip.style.display = 'block';
      const r = mk.getBoundingClientRect();
      const tw = tip.offsetWidth || 220;
      const th = tip.offsetHeight || 48;
      const left = Math.max(8, Math.min(r.left, window.innerWidth - tw - 8));
      const top = r.top - th - 6 >= 8 ? r.top - th - 6 : Math.min(r.bottom + 6, window.innerHeight - th - 8);
      tip.style.left = left + 'px';
      tip.style.top = Math.max(8, top) + 'px';
    }, true);

    document.addEventListener('mouseout', (e) => {
      const mk = e.target && e.target.closest ? e.target.closest('mark[data-sage-mark-id]') : null;
      if (!mk) return;
      const rel = e.relatedTarget && e.relatedTarget.closest
        ? e.relatedTarget.closest('mark[data-sage-mark-id]')
        : null;
      if (!rel || rel.getAttribute('data-sage-mark-id') !== mk.getAttribute('data-sage-mark-id')) {
        clearHover();
      }
    }, true);

    document.addEventListener('scroll', clearHover, true);
    document.addEventListener('mousedown', (e) => {
      window.__sageDownPt = [e.clientX, e.clientY];
      clearHover();
    }, true);
    document.addEventListener('click', (e) => {
      const mk = e.target && e.target.closest ? e.target.closest('mark[data-sage-mark-id]') : null;
      const pt = window.__sageDownPt;
      const moved = pt ? Math.hypot(e.clientX - pt[0], e.clientY - pt[1]) : 0;
      window.__sageClickedMarkId = (mk && moved < 6) ? mk.getAttribute('data-sage-mark-id') : null;
    }, true);

    if (typeof MutationObserver === 'function') {
      const scheduleReapply = () => {
        if (
          window.__sageObsTimer ||
          window.__sageMutating ||
          !window.__sageNeedsReapply ||
          !window.__sageNeedsReapply(false)
        ) {
          return;
        }
        const now = Date.now();
        const times = (window.__sageObsTimes || []).filter((ts) => now - ts < 10000);
        window.__sageObsTimes = times;
        const delay = times.length >= 16 ? Math.max(80, 10000 - (now - times[0]) + 20) : 80;
        window.__sageObsTimer = setTimeout(() => {
          window.__sageObsTimer = null;
          if (window.__sageMutating || !window.__sageNeedsReapply || !window.__sageNeedsReapply(true)) return;
          const tNow = Date.now();
          const recent = (window.__sageObsTimes || []).filter((ts) => tNow - ts < 10000);
          recent.push(tNow);
          window.__sageObsTimes = recent;
          if (window.__sageApplyMarks) window.__sageApplyMarks(false);
        }, delay);
      };

      window.__sageObs = new MutationObserver((muts) => {
        if (window.__sageMutating || !window.__sageMarksList || !window.__sageMarksList.length) return;
        const ext = muts.some((m) => {
          const t = m.target;
          const el = t && t.nodeType === 1 ? t : t && t.parentElement;
          return !el || !el.closest || !el.closest('#sage-mark-tooltip');
        });
        if (ext) scheduleReapply();
      });
      window.__sageObs.observe(document.body, {
        childList: true,
        subtree: true,
        characterData: true,
      });
    }
  }

  return applyMarks(true);
})()
