//! Isolated-world CDP Find-in-page (`GG2`, `BROWSER-PARITY-SPEC.md` d4):
//! `Page.createIsolatedWorld`, CSS Custom Highlight API (`::highlight(sage-find)` /
//! `::highlight(sage-find-active)`), bounded `TreeWalker` (500k chars / 1000 matches),
//! `scrollIntoView`, and interactive Find bar with Up/Down stepping and Escape clear.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, input::Input};
use serde_json::{Value, json};

use crate::theme::SagePalette;

use super::BrowserPane;
use super::chromium::{CdpError, ChromiumSession, FrameSnapshot};
use super::toolbar::nav_icon_btn;

pub const MAX_FIND_MATCHES: usize = 1000;

/// Result of an isolated-world CDP Find-in-page query (`GG2`, `BROWSER-PARITY-SPEC.md` d4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FindResult {
    pub active: usize,
    pub total: usize,
    pub capped: bool,
}

impl FindResult {
    pub fn badge_text(self) -> String {
        if self.total == 0 {
            "No results".to_owned()
        } else if self.capped {
            format!("{} of {}+", self.active, self.total)
        } else {
            format!("{} of {}", self.active, self.total)
        }
    }
}

const FIND_HIGHLIGHT_CSS: &str = "::highlight(sage-find){background-color:#f8e16c;color:#111;}\n\
::highlight(sage-find-active){background-color:#ff9632;color:#111;}";

const CLEAR_FIND_JS: &str = "(() => { \
  try { \
    if (typeof CSS !== 'undefined' && CSS.highlights) { \
      CSS.highlights.delete('sage-find'); \
      CSS.highlights.delete('sage-find-active'); \
    } \
    delete globalThis.__sageFind; \
  } catch (_) {} \
  return true; \
})()";

fn build_isolated_find_script(query: &str, step: i32) -> Result<Option<String>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let encoded = serde_json::to_string(trimmed)
        .map_err(|e| format!("Failed to encode search query: {e}"))?;
    Ok(Some(format!(
        "(() => {{ \
          const rawQ = ({encoded}); \
          const q = rawQ.toLowerCase(); \
          const step = {step}; \
          const maxMatches = {MAX_FIND_MATCHES}; \
          const maxChars = 500000; \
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
              const w = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT); \
              let scanned = 0; \
              let node; \
              while ((node = w.nextNode())) {{ \
                const parent = node.parentElement; \
                if (!parent || skip.has(parent.tagName)) continue; \
                if (parent.offsetParent === null) {{ \
                  const cs = getComputedStyle(parent); \
                  if (cs.display === 'none' || cs.visibility === 'hidden') continue; \
                }} \
                const txt = node.nodeValue || ''; \
                if (!txt) continue; \
                scanned += txt.length; \
                if (scanned > maxChars) break; \
                const low = txt.toLowerCase(); \
                let pos = 0; \
                while ((pos = low.indexOf(q, pos)) !== -1) {{ \
                  if (ranges.length >= maxMatches) {{ capped = true; break; }} \
                  const r = document.createRange(); \
                  r.setStart(node, pos); \
                  r.setEnd(node, pos + q.length); \
                  ranges.push(r); \
                  pos += q.length; \
                }} \
                if (capped) break; \
              }} \
            }} \
            st = {{ q, ranges, active: ranges.length > 0 ? 0 : -1, capped }}; \
            globalThis.__sageFind = st; \
          }} else {{ \
            const n = st.ranges.length; \
            st.active = ((st.active + step) % n + n) % n; \
          }} \
          clear(); \
          if (st.ranges.length === 0) return {{ active: 0, total: 0, capped: false }}; \
          const act = st.ranges[st.active]; \
          if (typeof CSS !== 'undefined' && CSS.highlights && typeof Highlight === 'function') {{ \
            try {{ \
              CSS.highlights.set('sage-find', new Highlight(...st.ranges)); \
              CSS.highlights.set('sage-find-active', new Highlight(act)); \
            }} catch (_) {{}} \
          }} \
          try {{ \
            const el = act.startContainer.parentElement; \
            if (el && typeof el.scrollIntoView === 'function') {{ \
              el.scrollIntoView({{ block: 'center', inline: 'nearest' }}); \
            }} \
          }} catch (_) {{}} \
          return {{ active: st.active + 1, total: st.ranges.length, capped: !!st.capped }}; \
        }})()"
    )))
}

fn parse_find_result(val: &Value) -> FindResult {
    FindResult {
        active: val.get("active").and_then(Value::as_u64).unwrap_or(0) as usize,
        total: val.get("total").and_then(Value::as_u64).unwrap_or(0) as usize,
        capped: val.get("capped").and_then(Value::as_bool).unwrap_or(false),
    }
}

impl ChromiumSession {
    fn ensure_find_world(&mut self) -> Result<i64, CdpError> {
        let tree = self.send_cdp("Page.getFrameTree", json!({}))?;
        let frame_id = tree
            .pointer("/frameTree/frame/id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| CdpError::Command("Failed to resolve top browser frame.".into()))?
            .to_owned();
        if self.find_frame_id.as_deref() == Some(frame_id.as_str())
            && let Some(ctx_id) = self.find_world_id
        {
            return Ok(ctx_id);
        }
        let _ = self.send_cdp("DOM.enable", json!({}));
        let _ = self.send_cdp("CSS.enable", json!({}));
        if let Ok(sheet) = self.send_cdp("CSS.createStyleSheet", json!({ "frameId": frame_id }))
            && let Some(sheet_id) = sheet["styleSheetId"].as_str()
        {
            let _ = self.send_cdp(
                "CSS.setStyleSheetText",
                json!({ "styleSheetId": sheet_id, "text": FIND_HIGHLIGHT_CSS }),
            );
        }
        let world = self.send_cdp(
            "Page.createIsolatedWorld",
            json!({ "frameId": frame_id, "worldName": "sage-find" }),
        )?;
        let ctx_id = world["executionContextId"]
            .as_i64()
            .ok_or_else(|| CdpError::Command("Failed to create isolated find world.".into()))?;
        self.find_frame_id = Some(frame_id);
        self.find_world_id = Some(ctx_id);
        Ok(ctx_id)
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
        let ctx_id = self.ensure_find_world()?;
        let res = match self.send_cdp(
            "Runtime.evaluate",
            json!({ "contextId": ctx_id, "expression": expr, "returnByValue": true }),
        ) {
            Ok(v) => v,
            Err(_) => {
                self.find_world_id = None;
                let fresh = self.ensure_find_world()?;
                self.send_cdp(
                    "Runtime.evaluate",
                    json!({ "contextId": fresh, "expression": expr, "returnByValue": true }),
                )?
            }
        };
        let result = parse_find_result(&res["result"]["value"]);
        let snap = self.capture_frame()?;
        Ok((result, snap))
    }

    pub(super) fn clear_find_in_page(&mut self) -> Result<FrameSnapshot, CdpError> {
        if let Some(ctx_id) = self.find_world_id {
            let _ = self.send_cdp(
                "Runtime.evaluate",
                json!({ "contextId": ctx_id, "expression": CLEAR_FIND_JS, "returnByValue": true }),
            );
        }
        self.capture_frame()
    }
}

pub(super) fn render_find_bar(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let badge = pane.find_matches.map(|r| (r.badge_text(), r.total == 0));
    let can_step = pane.find_matches.is_some_and(|r| r.total > 0);
    h_flex()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(6.0))
        .items_center()
        .bg(p.subcard)
        .debug_selector(|| "browser-find-bar".into())
        .border_b_1()
        .border_color(p.hairline)
        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
            let k = ev.keystroke.key.as_str();
            let m = ev.keystroke.modifiers;
            let primary = if cfg!(target_os = "macos") {
                m.platform
            } else {
                m.control
            };
            if k.eq_ignore_ascii_case("escape") {
                this.close_find_bar(cx);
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
            nav_icon_btn("browser-find-prev", IconName::ChevronUp, can_step, p)
                .debug_selector(|| "browser-find-prev".into())
                .when(can_step, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.step_find_in_page(-1, cx)))
                }),
        )
        .child(
            nav_icon_btn("browser-find-next", IconName::ChevronDown, can_step, p)
                .debug_selector(|| "browser-find-next".into())
                .when(can_step, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| this.step_find_in_page(1, cx)))
                }),
        )
        .child(
            nav_icon_btn("browser-find-close", IconName::Close, true, p)
                .debug_selector(|| "browser-find-close".into())
                .on_click(cx.listener(|this, _, _, cx| this.close_find_bar(cx))),
        )
        .into_any_element()
}
