//! Pinned browser tab exact-ID unpin (`A3`), wake snapshot handoff (`T1.2`), and debounced
//! left-rail pinned-icon hover pre-decode (`180 ms`) + Frozen-only pre-thaw (`500 ms`, `T1.5`, `F6`).

use std::time::{Duration, Instant};

use gpui::{App, Context, Entity, Task, Window};
use sage_workbench_store::PinnedAppScope;

use crate::browser::snapshot_cache::{
    CachedSnapshotFrame, SnapshotKey, decode_snapshot_record, lookup_shared_snapshot,
};
use crate::browser::{BrowserPane, BrowserTabState, normalize_pin_url};
use crate::state::HoveredRailPinnedApp;

use super::super::AgentRightPane;

const RAIL_HOVER_PREDECODE_DELAY: Duration = Duration::from_millis(180);
const RAIL_HOVER_PRETHAW_MAX_DURATION: Duration = Duration::from_secs(15);

struct PredecodedHoverSnapshot {
    app_id: String,
    frame: CachedSnapshotFrame,
}

#[derive(Default)]
pub(in crate::agent::right_pane) struct RailHoverPrewarmState {
    active_app_id: Option<String>,
    predecode_task: Option<Task<()>>,
    prethaw_task: Option<Task<()>>,
    prethawed_tab_id: Option<u64>,
    predecoded: Option<PredecodedHoverSnapshot>,
}

impl RailHoverPrewarmState {
    pub(in crate::agent::right_pane) fn drop_predecoded(&mut self, cx: &mut App) {
        if let Some(old) = self.predecoded.take() {
            crate::editor::image_tab::drop_render_image(old.frame.image, cx);
        }
    }
}

impl AgentRightPane {
    pub(in crate::agent::right_pane) fn toggle_browser_tab_pin(
        &mut self,
        id: u64,
        url: String,
        matched_app_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(app_id) = matched_app_id {
            if self
                .rail_hover_prewarm
                .predecoded
                .as_ref()
                .is_some_and(|p| p.app_id == app_id)
            {
                self.rail_hover_prewarm.drop_predecoded(cx);
            }
            BrowserPane::unpin_app_by_id_for_state(self.state.clone(), app_id, cx);
            cx.notify();
            return;
        }
        let title = self
            .state
            .read(cx)
            .browser_tab_meta(id)
            .and_then(|m| m.title.clone());
        let browser = self.browsers.get(&id).map(Entity::downgrade);
        BrowserPane::toggle_pin_url_for_state(
            self.state.clone(),
            Some(id),
            browser,
            title,
            url,
            cx,
        );
        cx.notify();
    }

    pub(super) fn take_predecoded_snapshot(
        &mut self,
        app_id: Option<&str>,
        dark_mode: bool,
        cx: &mut Context<Self>,
    ) -> Option<CachedSnapshotFrame> {
        let want = app_id?;
        if self
            .rail_hover_prewarm
            .predecoded
            .as_ref()
            .is_some_and(|p| p.app_id == want)
        {
            let entry = self.rail_hover_prewarm.predecoded.take()?;
            if entry.frame.dark_mode == dark_mode {
                return Some(entry.frame);
            }
            crate::editor::image_tab::drop_render_image(entry.frame.image, cx);
        }
        None
    }

    pub(super) fn install_wake_snapshot_if_available(
        &mut self,
        id: u64,
        browser: &Entity<BrowserPane>,
        saved_url: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let (app_id, url, dark_mode) = {
            let s = self.state.read(cx);
            let meta = s.browser_tab_meta(id);
            let aid = meta.and_then(|m| m.pinned_app_id.clone());
            let u = saved_url
                .map(str::to_owned)
                .or_else(|| meta.and_then(|m| m.url.clone()))
                .unwrap_or_default();
            (aid, u, s.palette().is_dark)
        };
        if let Some(frame) = self.take_predecoded_snapshot(app_id.as_deref(), dark_mode, cx) {
            browser.update(cx, |b, cx| b.install_cached_snapshot(frame, cx));
        } else if !url.trim().is_empty() {
            browser.update(cx, |b, cx| {
                b.restore_snapshot_for_wake(Some((app_id, url)), cx)
            });
        }
    }

    fn cancel_rail_hover_prewarm(&mut self, cx: &mut Context<Self>) {
        self.rail_hover_prewarm.active_app_id = None;
        self.rail_hover_prewarm.predecode_task = None;
        self.rail_hover_prewarm.prethaw_task = None;
        self.rail_hover_prewarm.drop_predecoded(cx);
        if let Some(prev_tid) = self.rail_hover_prewarm.prethawed_tab_id.take()
            && let Some(action) = self.browser_lifecycle.on_hover_leave(prev_tid)
        {
            self.apply_lifecycle_actions(vec![action], Instant::now(), None, cx);
        }
    }

    pub(in crate::agent::right_pane) fn dismiss_rail_hover_once_mounted(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).hovered_rail_pinned_app.is_some() {
            cx.defer_in(window, |this, _, cx| this.dismiss_rail_hover_prewarm(cx));
        }
    }

    /// Cancels hover pre-decode/pre-thaw and clears `hovered_rail_pinned_app` on window
    /// deactivation, Editor mode switch, or modal overlay (`F6`).
    pub(in crate::agent::right_pane) fn dismiss_rail_hover_prewarm(
        &mut self,
        cx: &mut Context<Self>,
    ) {
        let had_local = self.rail_hover_prewarm.active_app_id.is_some()
            || self.rail_hover_prewarm.prethawed_tab_id.is_some()
            || self.rail_hover_prewarm.predecoded.is_some();
        if had_local {
            self.cancel_rail_hover_prewarm(cx);
        }
        if self.state.read(cx).hovered_rail_pinned_app.is_some() {
            self.state
                .update(cx, |s, cx| s.clear_hovered_rail_pinned_app(cx));
        }
    }

    /// Drives the two-stage debounced rail pinned-icon hover pre-warm (`T1.5`):
    /// - `180 ms`: off-thread JPEG pre-decode into a single transient `RenderImage` slot.
    /// - `500 ms`: `Frozen`-only pre-thaw (`d2` invariant: NEVER wakes `Unloaded` or launches Chromium),
    ///   with a bounded `15 s` safety auto-refreeze timeout (`F6`).
    pub(in crate::agent::right_pane) fn sync_rail_hover_prewarm(&mut self, cx: &mut Context<Self>) {
        let hovered = self.state.read(cx).hovered_rail_pinned_app.clone();
        let next_id = hovered.as_ref().map(|h| h.app_id.as_str());
        if next_id == self.rail_hover_prewarm.active_app_id.as_deref() {
            return;
        }
        self.cancel_rail_hover_prewarm(cx);
        self.rail_hover_prewarm.active_app_id = hovered.as_ref().map(|h| h.app_id.clone());
        let Some(target) = hovered else {
            return;
        };
        self.spawn_rail_hover_predecode(target.clone(), cx);
        self.spawn_rail_hover_prethaw(&target, cx);
    }

    fn spawn_rail_hover_predecode(&mut self, target: HoveredRailPinnedApp, cx: &mut Context<Self>) {
        let (profile_dir, dark_mode) = {
            let s = self.state.read(cx);
            (s.runtime.profile_dir().to_path_buf(), s.palette().is_dark)
        };
        let svg = cx.svg_renderer();
        let app_id = target.app_id.clone();
        let origin = target.origin;
        self.rail_hover_prewarm.predecode_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(RAIL_HOVER_PREDECODE_DELAY)
                .await;
            let still_hovered = this
                .read_with(cx, |pane, _| {
                    pane.rail_hover_prewarm.active_app_id.as_deref() == Some(app_id.as_str())
                })
                .unwrap_or(false);
            if !still_hovered {
                return;
            }
            let key = SnapshotKey::PinnedApp(app_id.clone());
            let decoded = cx
                .background_executor()
                .spawn(async move {
                    let rec = lookup_shared_snapshot(&profile_dir, &key, &origin, dark_mode)?;
                    decode_snapshot_record(&rec, &svg)
                })
                .await;
            let Some(frame) = decoded else {
                return;
            };
            let _ = this.update(cx, |pane, cx| {
                pane.rail_hover_prewarm.predecode_task = None;
                let cur_dark = pane.state.read(cx).palette().is_dark;
                if pane.rail_hover_prewarm.active_app_id.as_deref() == Some(app_id.as_str())
                    && frame.dark_mode == cur_dark
                {
                    pane.rail_hover_prewarm.drop_predecoded(cx);
                    pane.rail_hover_prewarm.predecoded =
                        Some(PredecodedHoverSnapshot { app_id, frame });
                } else {
                    crate::editor::image_tab::drop_render_image(frame.image, cx);
                }
            });
        }));
    }

    fn spawn_rail_hover_prethaw(&mut self, target: &HoveredRailPinnedApp, cx: &mut Context<Self>) {
        let matching_tab = {
            let s = self.state.read(cx);
            let active_pid = s.active_project.as_ref().map(|p| p.id.as_str());
            let norm = normalize_pin_url(&target.url);
            s.browser_tabs.iter().find_map(|t| {
                let in_scope =
                    target.scope == PinnedAppScope::Global || t.project_id.as_deref() == active_pid;
                let matched = t.pinned_app_id.as_deref() == Some(target.app_id.as_str())
                    || (norm.is_some() && t.url.as_deref().and_then(normalize_pin_url) == norm);
                (in_scope && matched).then_some(t.id)
            })
        };
        let Some(tid) = matching_tab else {
            return;
        };
        if self.browser_lifecycle.state(tid) != BrowserTabState::Frozen {
            return;
        }
        let app_id = target.app_id.clone();
        let delay = self.browser_lifecycle.policy().hover_prethaw_delay;
        self.rail_hover_prewarm.prethaw_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let prethawed = this
                .update(cx, |pane, cx| {
                    if pane.rail_hover_prewarm.active_app_id.as_deref() != Some(app_id.as_str()) {
                        return false;
                    }
                    if let Some(action) = pane.browser_lifecycle.on_hover_rest(tid) {
                        pane.rail_hover_prewarm.prethawed_tab_id = Some(tid);
                        pane.apply_lifecycle_actions(vec![action], Instant::now(), None, cx);
                        return true;
                    }
                    false
                })
                .unwrap_or(false);
            if !prethawed {
                return;
            }
            cx.background_executor()
                .timer(RAIL_HOVER_PRETHAW_MAX_DURATION)
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.rail_hover_prewarm.prethaw_task = None;
                if pane.rail_hover_prewarm.prethawed_tab_id == Some(tid) {
                    pane.rail_hover_prewarm.prethawed_tab_id = None;
                    if let Some(action) = pane.browser_lifecycle.on_hover_leave(tid) {
                        pane.apply_lifecycle_actions(vec![action], Instant::now(), None, cx);
                    }
                }
            });
        }));
    }
}
