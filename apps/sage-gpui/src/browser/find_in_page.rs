//! Isolated-world CDP Find-in-page (`GG2`, `BROWSER-PARITY-SPEC.md` d4):
//! `Page.createIsolatedWorld`, CSS Custom Highlight API (`::highlight(sage-find)` /
//! `::highlight(sage-find-active)`), bounded `TreeWalker` (500k chars / 1000 matches),
//! `scrollIntoView`, and interactive Find bar with Up/Down stepping and Escape clear.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _,
    px, relative,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, input::Input};
use serde_json::{Value, json};

use crate::theme::SagePalette;

use super::BrowserPane;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::toolbar::nav_icon_btn;

pub(super) const MAX_FIND_MATCHES: usize = 1000;

/// Result of an isolated-world CDP Find-in-page query (`GG2`, `P3-7`, `BROWSER-PARITY-SPEC.md` d4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct FindResult {
    pub active: usize,
    pub total: usize,
    pub capped: bool,
    pub error: bool,
}

pub fn format_find_badge(active: usize, total: usize, capped: bool, error: bool) -> String {
    if error {
        "Search unavailable".to_owned()
    } else if total == 0 {
        "No results".to_owned()
    } else if capped {
        format!("{active} of {total}+")
    } else {
        format!("{active} of {total}")
    }
}

impl FindResult {
    pub(super) fn badge_text(self) -> String {
        format_find_badge(self.active, self.total, self.capped, self.error)
    }
}

const FIND_HIGHLIGHT_CSS: &str = "::highlight(sage-find){background-color:#f8e16c;color:#111;}\n\
::highlight(sage-find-active){background-color:#ff9632;color:#111;}";

const CLEAR_FIND_JS: &str = "new Promise((resolve) => { \
  let done = false; \
  const go = () => { if (!done) { done = true; resolve(true); } }; \
  try { \
    if (typeof CSS !== 'undefined' && CSS.highlights) { \
      CSS.highlights.delete('sage-find'); \
      CSS.highlights.delete('sage-find-active'); \
    } \
    delete globalThis.__sageFind; \
  } catch (_) {} \
  setTimeout(go, 120); \
  if (typeof requestAnimationFrame === 'function') { \
    requestAnimationFrame(() => requestAnimationFrame(go)); \
  } else { go(); } \
})";

fn build_isolated_find_script(query: &str, step: i32) -> Result<Option<String>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let encoded = serde_json::to_string(trimmed)
        .map_err(|e| format!("Failed to encode search query: {e}"))?;
    let css = serde_json::to_string(FIND_HIGHLIGHT_CSS)
        .map_err(|e| format!("Failed to encode find CSS: {e}"))?;
    Ok(Some(format!(
        "new Promise((resolve) => {{ \
          const finish = (out) => {{ \
            let done = false; \
            const go = () => {{ if (!done) {{ done = true; resolve(out); }} }}; \
            setTimeout(go, 120); \
            if (typeof requestAnimationFrame === 'function') {{ \
              requestAnimationFrame(() => requestAnimationFrame(go)); \
            }} else {{ go(); }} \
          }}; \
          const rawQ = ({encoded}); \
          const q = rawQ.toLowerCase(); \
          const step = {step}; \
          const maxMatches = {MAX_FIND_MATCHES}; \
          const maxChars = 500000; \
          if (typeof CSSStyleSheet === 'function' && document.adoptedStyleSheets) {{ \
            try {{ \
              let sh = globalThis.__sageFindSheet; \
              if (!sh) {{ sh = new CSSStyleSheet(); sh.replaceSync({css}); globalThis.__sageFindSheet = sh; }} \
              if (!document.adoptedStyleSheets.includes(sh)) {{ \
                document.adoptedStyleSheets = [...document.adoptedStyleSheets, sh]; \
              }} \
            }} catch (_) {{}} \
          }} \
          const clear = () => {{ \
            if (typeof CSS !== 'undefined' && CSS.highlights) {{ \
              CSS.highlights.delete('sage-find'); \
              CSS.highlights.delete('sage-find-active'); \
            }} \
          }}; \
          let st = globalThis.__sageFind; \
          const reuse = step !== 0 && st && st.q === q && Array.isArray(st.ranges) \
            && st.ranges.length > 0 && st.ranges[0].startContainer && st.ranges[0].startContainer.isConnected; \
          if (!reuse) {{ \
            const ranges = []; \
            let capped = false; \
            if (document.body) {{ \
              const skip = new Set(['SCRIPT','STYLE','NOSCRIPT','TEMPLATE','TEXTAREA','INPUT']); \
              const blocks = new Set(['P','DIV','LI','TR','TD','TH','H1','H2','H3','H4','H5','H6','PRE','BLOCKQUOTE','SECTION','ARTICLE','HEADER','FOOTER','MAIN','ASIDE','NAV','DT','DD','FIGCAPTION','BR','HR']); \
              const blockOf = (el) => {{ \
                let cur = el; \
                while (cur && cur !== document.body) {{ \
                  if (blocks.has(cur.tagName)) return cur; \
                  cur = cur.parentElement; \
                }} \
                return document.body; \
              }}; \
              const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT); \
              const segs = []; \
              let joined = ''; \
              let scanned = 0; \
              let prevBlock = null; \
              let node; \
              while ((node = w.nextNode())) {{ \
                const parent = node.parentElement; \
                if (!parent || skip.has(parent.tagName)) continue; \
                const cs = getComputedStyle(parent); \
                if (cs.display === 'none' || cs.visibility === 'hidden' || cs.opacity === '0' \
                  || cs.fontSize === '0px' || cs.clip === 'rect(0px, 0px, 0px, 0px)' || cs.clipPath === 'inset(50%)') continue; \
                const pr = parent.getBoundingClientRect(); \
                if (pr.width <= 1 && pr.height <= 1 && cs.overflow === 'hidden') continue; \
                const txt = node.nodeValue || ''; \
                if (!txt) continue; \
                if (scanned + txt.length > maxChars) {{ capped = true; break; }} \
                const blk = blockOf(parent); \
                if (prevBlock && blk !== prevBlock) {{ joined += '\\0'; }} \
                prevBlock = blk; \
                const low = txt.toLowerCase(); \
                segs.push({{ node, start: joined.length, lowLen: low.length, origLen: txt.length }}); \
                joined += low; \
                scanned += txt.length; \
              }} \
              const loc = (idx) => {{ \
                let lo = 0, hi = segs.length - 1; \
                while (lo <= hi) {{ \
                  const mid = (lo + hi) >> 1; \
                  const s = segs[mid]; \
                  if (idx < s.start) hi = mid - 1; \
                  else if (idx >= s.start + s.lowLen) lo = mid + 1; \
                  else return [s.node, Math.min(idx - s.start, s.origLen)]; \
                }} \
                return null; \
              }}; \
              let pos = 0; \
              while ((pos = joined.indexOf(q, pos)) !== -1) {{ \
                if (ranges.length >= maxMatches) {{ capped = true; break; }} \
                const a = loc(pos), b = loc(pos + q.length - 1); \
                if (a && b) {{ \
                  try {{ \
                    const r = document.createRange(); \
                    r.setStart(a[0], a[1]); \
                    r.setEnd(b[0], Math.min(b[1] + 1, (b[0].nodeValue || '').length)); \
                    const rect = r.getBoundingClientRect(); \
                    if (r.getClientRects().length > 0 && rect.width >= 1 && rect.height >= 1) ranges.push(r); \
                  }} catch (_) {{}} \
                }} \
                pos += q.length; \
              }} \
            }} \
            st = {{ q, ranges, active: ranges.length > 0 ? 0 : -1, capped }}; \
            globalThis.__sageFind = st; \
          }} else {{ \
            const n = st.ranges.length; \
            st.active = ((st.active + step) % n + n) % n; \
          }} \
          clear(); \
          if (st.ranges.length === 0) return finish({{ active: 0, total: 0, capped: false }}); \
          const act = st.ranges[st.active]; \
          if (typeof CSS !== 'undefined' && CSS.highlights && typeof Highlight === 'function') {{ \
            try {{ \
              const allHl = new Highlight(...st.ranges); \
              allHl.priority = 0; \
              const actHl = new Highlight(act); \
              actHl.priority = 1; \
              CSS.highlights.set('sage-find', allHl); \
              CSS.highlights.set('sage-find-active', actHl); \
            }} catch (_) {{}} \
          }} \
          try {{ \
            const rect = act.getBoundingClientRect(); \
            if (rect && rect.height > 0) {{ \
              const dy = rect.top - (window.innerHeight - rect.height) / 2; \
              const dx = rect.left - (window.innerWidth - rect.width) / 2; \
              if (Math.abs(dy) > 24 || rect.left < 0 || rect.right > window.innerWidth) {{ \
                window.scrollBy({{ top: dy, left: rect.left < 0 || rect.right > window.innerWidth ? dx : 0, behavior: 'instant' }}); \
              }} \
            }} else {{ \
              const el = act.startContainer.parentElement; \
              if (el && typeof el.scrollIntoView === 'function') el.scrollIntoView({{ block: 'center', inline: 'nearest' }}); \
            }} \
          }} catch (_) {{}} \
          finish({{ active: st.active + 1, total: st.ranges.length, capped: !!st.capped }}); \
        }})"
    )))
}

fn parse_find_result(val: &Value) -> FindResult {
    FindResult {
        active: val.get("active").and_then(Value::as_u64).unwrap_or(0) as usize,
        total: val.get("total").and_then(Value::as_u64).unwrap_or(0) as usize,
        capped: val.get("capped").and_then(Value::as_bool).unwrap_or(false),
        error: false,
    }
}

impl ChromiumSession {
    pub(super) fn ensure_isolated_world(&mut self) -> Result<i64, CdpError> {
        let frame_id = match self.audio.top_frame_id.clone() {
            Some(id) => id,
            None => {
                let tree = self.send_cdp("Page.getFrameTree", json!({}))?;
                tree.pointer("/frameTree/frame/id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        CdpError::Command("Failed to resolve top browser frame.".into())
                    })?
                    .to_owned()
            }
        };
        if self.find_frame_id.as_deref() == Some(frame_id.as_str())
            && let Some(ctx_id) = self.find_world_id
        {
            return Ok(ctx_id);
        }
        let world = self.send_cdp(
            "Page.createIsolatedWorld",
            json!({ "frameId": frame_id, "worldName": "sage-isolated" }),
        )?;
        let ctx_id = world["executionContextId"]
            .as_i64()
            .ok_or_else(|| CdpError::Command("Failed to create isolated world.".into()))?;
        self.find_frame_id = Some(frame_id);
        self.find_world_id = Some(ctx_id);
        Ok(ctx_id)
    }

    /// Evaluates JS in the cached per-frame isolated world (`P3-4`), retrying once if the
    /// execution context was invalidated by a reload.
    pub(super) fn eval_in_isolated_world(
        &mut self,
        expression: &str,
        await_promise: bool,
    ) -> Result<Value, CdpError> {
        let eval_with = |this: &mut Self, cid: i64| {
            this.send_cdp(
                "Runtime.evaluate",
                json!({
                    "contextId": cid,
                    "expression": expression,
                    "awaitPromise": await_promise,
                    "returnByValue": true,
                }),
            )
        };
        let cid = self.ensure_isolated_world()?;
        let res = match eval_with(self, cid) {
            Ok(v) => v,
            Err(e) if e.is_transport() || matches!(e, CdpError::Timeout(_)) => return Err(e),
            Err(_) => {
                self.find_world_id = None;
                let fresh = self.ensure_isolated_world()?;
                eval_with(self, fresh)?
            }
        };
        Ok(res["result"]["value"].clone())
    }

    pub(super) fn find_in_page(
        &mut self,
        query: &str,
        step: i32,
    ) -> Result<(FindResult, FrameSnapshot), CdpError> {
        let Some(expr) = build_isolated_find_script(query, step).map_err(CdpError::Command)? else {
            let snap = self.clear_find_in_page()?;
            return Ok((FindResult::default(), snap));
        };
        let val = self.eval_in_isolated_world(&expr, true)?;
        let result = parse_find_result(&val);
        self.drain_stale_screencast_frames();
        let snap = self.capture_frame()?;
        Ok((result, snap))
    }

    pub(super) fn clear_find_in_page(&mut self) -> Result<FrameSnapshot, CdpError> {
        if let Some(ctx_id) = self.find_world_id {
            let _ = self.send_cdp(
                "Runtime.evaluate",
                json!({
                    "contextId": ctx_id,
                    "expression": CLEAR_FIND_JS,
                    "awaitPromise": true,
                    "returnByValue": true,
                }),
            );
        }
        self.drain_stale_screencast_frames();
        self.capture_frame()
    }
}

pub(super) fn render_find_bar(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let badge = pane
        .find_matches
        .map(|r| (r.badge_text(), r.error || r.total == 0));
    let can_step = pane.find_matches.is_some_and(|r| !r.error && r.total > 0);
    // JJ1: float Find as a top-right overlay pill over the preview surface (like Chrome/ChatGPT)
    // so opening/closing Find never resizes the viewport or causes a 34 px page jump.
    h_flex()
        .absolute()
        .top(px(8.0))
        .right(px(12.0))
        .w(px(336.0))
        .max_w(relative(0.92))
        .h(px(36.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .rounded(px(10.0))
        .bg(p.card)
        .shadow_md()
        .debug_selector(|| "browser-find-bar".into())
        .border_1()
        .border_color(p.hairline_strong)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
            let k = ev.keystroke.key.as_str();
            let m = ev.keystroke.modifiers;
            let primary = if cfg!(target_os = "macos") {
                m.platform
            } else {
                m.control
            };
            if k.eq_ignore_ascii_case("escape") {
                this.close_find_bar(window, cx);
                cx.stop_propagation();
            } else if k.eq_ignore_ascii_case("f3")
                || (primary && !m.alt && k.eq_ignore_ascii_case("g"))
            {
                this.step_find_in_page(if m.shift { -1 } else { 1 }, cx);
                cx.stop_propagation();
            } else if k.eq_ignore_ascii_case("enter") && m.shift {
                this.step_find_in_page(-1, cx);
                cx.stop_propagation();
            }
        }))
        .child(
            Icon::new(IconName::Search)
                .size(px(13.0))
                .text_color(p.text_muted),
        )
        .child(
            div().flex_1().min_w_0().child(
                Input::new(&pane.find_input)
                    .small()
                    .appearance(false)
                    .bordered(false),
            ),
        )
        .when_some(badge, |el, (txt, is_zero)| {
            el.child(
                div()
                    .id("browser-find-badge")
                    .debug_selector(|| "browser-find-badge".into())
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .bg(p.row_selected)
                    .text_size(px(11.0))
                    .text_color(if is_zero { p.danger } else { p.text_secondary })
                    .child(txt),
            )
        })
        .child(
            nav_icon_btn(
                "browser-find-prev",
                IconName::ChevronUp,
                "Previous match",
                can_step,
                p,
            )
            .debug_selector(|| "browser-find-prev".into())
            .when(can_step, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.step_find_in_page(-1, cx)))
            }),
        )
        .child(
            nav_icon_btn(
                "browser-find-next",
                IconName::ChevronDown,
                "Next match",
                can_step,
                p,
            )
            .debug_selector(|| "browser-find-next".into())
            .when(can_step, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.step_find_in_page(1, cx)))
            }),
        )
        .child(
            nav_icon_btn("browser-find-close", IconName::Close, "Close find", true, p)
                .debug_selector(|| "browser-find-close".into())
                .on_click(cx.listener(|this, _, window, cx| this.close_find_bar(window, cx))),
        )
        .into_any_element()
}
