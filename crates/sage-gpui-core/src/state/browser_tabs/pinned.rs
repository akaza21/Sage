//! Pinned-app browser tab identity within one chat, durable `pinned_app_id`
//! persistence (`F2`), SSO-safe origin matching (`F8`), and rail hover signal (`T1.5`, `F6`).

use gpui::Context;

use crate::browser::{normalize_pin_url, origin_of_url, validate_and_normalize_url};

use super::super::browser_tab_writer::PersistOp;
use super::super::{BrowserTabMeta, HoveredRailPinnedApp, RightPaneLens, WorkbenchState};

fn tab_on_app_origin(tab: &BrowserTabMeta, target_origin: Option<&str>) -> bool {
    let Some(expected) = target_origin else {
        return true;
    };
    tab.url
        .as_deref()
        .is_none_or(|u| u.trim().is_empty() || origin_of_url(u).as_deref() == Some(expected))
}

impl WorkbenchState {
    pub fn open_or_focus_pinned_app(
        &mut self,
        app_id: String,
        url: String,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        let normalized = match validate_and_normalize_url(&url) {
            Ok(parsed) => parsed.to_string(),
            Err(err) => {
                self.push_toast(err.public_message(), true);
                cx.notify();
                return None;
            }
        };
        let norm_key = normalize_pin_url(&normalized);
        let target_origin = origin_of_url(&normalized);
        let of_app = |t: &&BrowserTabMeta| {
            t.pinned_app_id.as_deref() == Some(app_id.as_str())
                && tab_on_app_origin(t, target_origin.as_deref())
        };
        let on_page = |t: &&BrowserTabMeta| {
            norm_key.is_some() && t.url.as_deref().and_then(normalize_pin_url) == norm_key
        };
        let open = (self.open_chat_browser_tabs().find(of_app))
            .or_else(|| self.open_chat_browser_tabs().find(on_page))
            .map(|t| t.id);
        let id = match open {
            Some(id) => {
                self.open_right_pane_lens(RightPaneLens::Browser(id), cx);
                id
            }
            None => {
                self.insert_browser_tab_internal(None, None, Some(normalized), None, true, cx)?
            }
        };
        if let Some(tab) = self.browser_tabs.iter_mut().find(|t| t.id == id)
            && tab.pinned_app_id.as_ref() != Some(&app_id)
        {
            tab.pinned_app_id = Some(app_id);
            if let Some(row) = self.persisted_row_for(id) {
                self.send_tab_op(PersistOp::UpsertBatch(vec![row]), Some(cx));
            }
        }
        cx.notify();
        Some(id)
    }

    pub fn set_hovered_rail_pinned_app(
        &mut self,
        next: Option<HoveredRailPinnedApp>,
        source_app_id: &str,
        cx: &mut Context<Self>,
    ) {
        let changed = match next {
            Some(target) if self.hovered_rail_pinned_app.as_ref() != Some(&target) => {
                self.hovered_rail_pinned_app = Some(target);
                true
            }
            None if self
                .hovered_rail_pinned_app
                .as_ref()
                .is_some_and(|cur| cur.app_id == source_app_id) =>
            {
                self.hovered_rail_pinned_app = None;
                true
            }
            _ => false,
        };
        if changed {
            cx.notify();
        }
    }

    pub fn clear_hovered_rail_pinned_app(&mut self, cx: &mut Context<Self>) {
        if self.hovered_rail_pinned_app.take().is_some() {
            cx.notify();
        }
    }

    pub fn clear_pinned_app_binding(&mut self, app_id: &str, cx: &mut Context<Self>) {
        let mut dirty_ids = Vec::new();
        for tab in &mut self.browser_tabs {
            if tab.pinned_app_id.as_deref() == Some(app_id) {
                tab.pinned_app_id = None;
                dirty_ids.push(tab.id);
            }
        }
        let mut changed = !dirty_ids.is_empty();
        for tid in dirty_ids {
            self.schedule_debounced_tab_persist(tid, cx);
        }
        if self
            .hovered_rail_pinned_app
            .as_ref()
            .is_some_and(|h| h.app_id == app_id)
        {
            self.hovered_rail_pinned_app = None;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    pub fn pinned_apps_changed(&mut self, words: &'static str) {
        self.pinned_apps_rev = self.pinned_apps_rev.wrapping_add(1);
        self.rail_revision = self.rail_revision.wrapping_add(1);
        self.push_toast(words, false);
    }
}
