//! Multi-tab browser lifecycle in the Agent right pane (`BP-0`, `d2`, `R4`):
//! single `BrowserTabLifecycle` owner driving Awake / Frozen / Unloaded / Waking transitions,
//! hover pre-thaw (frozen only), per-tab mute, and cached loopback dev-server discovery.

mod keep_alive;
mod pinned_ux;

pub(super) use pinned_ux::RailHoverPrewarmState;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Entity, Window};

use crate::browser::lifecycle::KeepAliveTabRef;
use crate::browser::{BrowserPane, BrowserTabState, LifecycleAction, shared_host_memory_bytes};
use crate::state::{BrowserTabMetaPatch, RightPaneLens};

use super::AgentRightPane;

impl AgentRightPane {
    pub(super) fn mount_browser_tab(
        &mut self,
        id: u64,
        autoload_saved_url: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BrowserPane> {
        let now = Instant::now();
        let existing = self.browsers.get(&id).cloned();
        let meta = self.state.read(cx).browser_tab_meta(id).cloned();
        let saved_url = autoload_saved_url
            .then_some(meta.as_ref().and_then(|m| m.url.clone()))
            .flatten();
        let browser = match existing {
            Some(b) => b,
            None => {
                let state = self.state.clone();
                let b = cx.new(|cx| BrowserPane::new_for_tab(state, id, window, cx));
                self.state
                    .update(cx, |s, _| s.browser_panes.register(id, b.downgrade()));
                self.browsers.insert(id, b.clone());
                if meta.as_ref().is_some_and(|m| m.muted) {
                    b.update(cx, |pane, cx| pane.set_muted(true, cx));
                }
                b
            }
        };
        let pending_popup = self
            .state
            .update(cx, |s, _| s.take_pending_browser_popup(id));
        let lc_state = self.browser_lifecycle.state(id);
        let needs_wake = browser.read(cx).is_idle()
            && matches!(
                lc_state,
                BrowserTabState::Unloaded | BrowserTabState::Waking
            );
        let (sw, sh, scale) = keep_alive::estimated_browser_content_bounds(
            self.root_bounds.get(),
            self.state.read(cx),
            window,
        );
        if needs_wake || lc_state == BrowserTabState::Frozen {
            self.install_wake_snapshot_if_available(id, &browser, saved_url.as_deref(), cx);
        }
        browser.update(cx, |b, cx| {
            b.seed_initial_viewport_bounds(sw, sh, scale);
            b.set_frozen(false, cx);
            b.set_visible(true, cx);
            if let Some(handle) = pending_popup {
                b.attach_adopted_popup(handle, window, cx);
            } else if needs_wake && let Some(url) = saved_url {
                b.load_url(url, window, cx);
            }
        });
        if lc_state != BrowserTabState::Awake {
            self.browser_lifecycle.mark_awake(id, now);
            self.set_tab_state(id, BrowserTabState::Awake, cx);
        }
        browser
    }

    pub(super) fn sync_browser_tabs_lifecycle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        let (
            pending_navs,
            pending_unloads,
            tabs_snapshot,
            tab_descriptors,
            tab_pinned_ids,
            open_projects,
            active_visible_id,
            hover_sig,
            pinned_rev,
        ) = self.state.update(cx, |s, _| {
            let navs = std::mem::take(&mut s.pending_browser_navs);
            let unloads = s.take_pending_browser_unloads();
            let tabs: Vec<_> = s
                .browser_tabs
                .iter()
                .map(|t| (t.id, t.audible, t.muted))
                .collect();
            let descs = keep_alive::tab_keep_alive_descriptors(&s.browser_tabs);
            let pinned_ids = keep_alive::tab_pinned_app_ids(&s.browser_tabs);
            let projects = keep_alive::distinct_tab_projects(&s.browser_tabs);
            let in_agent = s.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
                && s.right_pane_open
                && s.overlay.is_none();
            let active = match s.right_pane_lens {
                RightPaneLens::Browser(id) if in_agent => Some(id),
                _ => None,
            };
            let active_url = active.and_then(|id| s.browser_tab_meta(id)?.url.clone());
            let sig = (
                in_agent,
                s.active_chat_id.clone(),
                s.right_pane_lens,
                active_url,
            );
            (
                navs,
                unloads,
                tabs,
                descs,
                pinned_ids,
                projects,
                active,
                sig,
                s.pinned_apps_rev,
            )
        });
        if self.browser_hover.last_context_sig.as_ref() != Some(&hover_sig) {
            self.browser_hover.last_context_sig = Some(hover_sig);
            self.dismiss_browser_tab_hover(cx);
        }
        // W7 (P2-5): route crash/stop/teardown unloads through BrowserTabLifecycle::mark_unloaded.
        // Keep the active visible pane mounted (e.g. Fallback or Stopped UI) so it never loops;
        // drop hidden unloaded panes so re-selecting them wakes cleanly from meta.url.
        for dead_id in pending_unloads {
            self.browser_lifecycle.mark_unloaded(dead_id);
            if Some(dead_id) != active_visible_id && self.browsers.remove(&dead_id).is_some() {
                self.state
                    .update(cx, |s, _| s.browser_panes.unregister(dead_id));
            }
        }
        let open_ids: HashSet<u64> = tabs_snapshot.iter().map(|(id, _, _)| *id).collect();
        if !tabs_snapshot.is_empty()
            && self
                .browser_lifecycle
                .begin_keep_alive_refresh(pinned_rev, &open_projects)
        {
            let rt = self.state.read(cx).runtime.clone();
            cx.spawn(async move |this, cx| {
                let rules = cx
                    .background_executor()
                    .spawn(async move { keep_alive::load_keep_alive_rules(&rt, &open_projects) })
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    pane.browser_lifecycle
                        .apply_keep_alive_rules(pinned_rev, rules);
                    cx.notify();
                });
            })
            .detach();
        }
        self.sync_browser_tab_bounds_and_evict_closed(&open_ids, cx);
        if self.browser_hover.last_active_tab != active_visible_id {
            if let Some(prev_id) = self.browser_hover.last_active_tab
                && open_ids.contains(&prev_id)
            {
                self.capture_browser_tab_thumbnail_async(prev_id, cx);
            }
            self.browser_hover.last_active_tab = active_visible_id;
        }
        self.browsers.retain(|id, _| {
            let keep = open_ids.contains(id)
                && (Some(*id) == active_visible_id
                    || self.browser_lifecycle.state(*id) != BrowserTabState::Unloaded);
            if !keep {
                self.state
                    .update(cx, |s, _| s.browser_panes.unregister(*id));
            }
            keep
        });
        self.browser_lifecycle.retain_ids(&open_ids);
        for &(id, audible, muted) in &tabs_snapshot {
            let init = if self.browsers.contains_key(&id) {
                BrowserTabState::Awake
            } else {
                BrowserTabState::Unloaded
            };
            self.browser_lifecycle.register(id, init);
            self.browser_lifecycle
                .set_audio_state(id, audible, muted, now);
        }
        let desc_refs: Vec<KeepAliveTabRef<'_>> = tab_descriptors
            .iter()
            .map(|(id, pid, url, orig)| (*id, pid.as_deref(), url.as_deref(), orig.as_deref()))
            .collect();
        let pinned_refs: Vec<(u64, &str)> = tab_pinned_ids
            .iter()
            .map(|(id, a)| (*id, a.as_str()))
            .collect();
        self.browser_lifecycle
            .resolve_keep_alive_tabs_with_pinned(&desc_refs, &pinned_refs);
        for (id, url) in pending_navs {
            if open_ids.contains(&id) {
                let b = self.mount_browser_tab(id, false, window, cx);
                b.update(cx, |pane, cx| pane.load_url(url, window, cx));
            }
        }
        let mut actions = self
            .browser_lifecycle
            .set_visible_tab(active_visible_id, now);
        for (&id, b) in &self.browsers {
            let vis = Some(id) == active_visible_id;
            b.update(cx, |pane, cx| pane.set_visible(vis, cx));
        }
        // Y6 (P2-5): never reuse a stale RSS reading on every render — pass `0` here and apply
        // fresh RSS samples exactly once from the dedicated bounded `schedule_memory_sample_timer`.
        actions.extend(self.browser_lifecycle.tick(now, 0));
        self.apply_lifecycle_actions(actions, now, Some(window), cx);
        self.schedule_lifecycle_timer(cx);
        self.schedule_memory_sample_timer(cx);
    }

    fn set_tab_state(&self, id: u64, st: BrowserTabState, cx: &mut Context<Self>) {
        let patch = BrowserTabMetaPatch {
            lifecycle_state: Some(st),
            ..Default::default()
        };
        self.state
            .update(cx, |s, cx| s.apply_browser_tab_patch(id, patch, cx));
    }

    fn apply_lifecycle_actions(
        &mut self,
        actions: Vec<LifecycleAction>,
        now: Instant,
        mut window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for action in actions {
            match action {
                LifecycleAction::Wake { id, from_frozen } => {
                    if from_frozen && let Some(browser) = self.browsers.get(&id).cloned() {
                        self.install_wake_snapshot_if_available(id, &browser, None, cx);
                        browser.update(cx, |b, cx| {
                            b.set_frozen(false, cx);
                            b.set_visible(true, cx);
                        });
                        self.browser_lifecycle.mark_awake(id, now);
                        self.set_tab_state(id, BrowserTabState::Awake, cx);
                        changed = true;
                    } else if let Some(win) = window.as_deref_mut() {
                        let _ = self.mount_browser_tab(id, true, win, cx);
                        changed = true;
                    }
                }
                LifecycleAction::Freeze(id) => {
                    self.capture_browser_tab_thumbnail_async(id, cx);
                    if let Some(browser) = self.browsers.get(&id) {
                        browser.update(cx, |b, cx| b.set_frozen(true, cx));
                    }
                    self.set_tab_state(id, BrowserTabState::Frozen, cx);
                    changed = true;
                }
                LifecycleAction::Unload(id) => {
                    self.capture_browser_tab_thumbnail_async(id, cx);
                    let mut patch = BrowserTabMetaPatch {
                        lifecycle_state: Some(BrowserTabState::Unloaded),
                        ..Default::default()
                    };
                    let removed = self.browsers.remove(&id);
                    if let Some(ref browser) = removed {
                        let b = browser.read(cx);
                        changed = true;
                        patch.url = b.current_url().map(str::to_owned);
                        patch.title = b.tab_title();
                        patch.audible = Some(false);
                        patch.loading = Some(false);
                    }
                    self.state.update(cx, |s, cx| {
                        if removed.is_some() {
                            s.browser_panes.unregister(id);
                        }
                        s.apply_browser_tab_patch(id, patch, cx);
                    });
                }
                LifecycleAction::PreThaw(id) => {
                    if let Some(browser) = self.browsers.get(&id) {
                        browser.update(cx, |b, cx| b.set_frozen(false, cx));
                    }
                }
            }
        }
        if changed {
            cx.notify();
        }
    }

    fn schedule_lifecycle_timer(&mut self, cx: &mut Context<Self>) {
        let Some(deadline) = self.browser_lifecycle.next_deadline() else {
            self.browser_lifecycle_task = None;
            return;
        };
        if self
            .browser_lifecycle_task
            .as_ref()
            .is_some_and(|(scheduled, _)| *scheduled == deadline)
        {
            return;
        }
        let wait = deadline.saturating_duration_since(Instant::now());
        self.browser_lifecycle_task = Some((
            deadline,
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |pane, cx| {
                    pane.browser_lifecycle_task = None;
                    let now = Instant::now().max(deadline);
                    let actions = pane.browser_lifecycle.tick(now, 0);
                    pane.apply_lifecycle_actions(actions, now, None, cx);
                    pane.schedule_lifecycle_timer(cx);
                });
            }),
        ));
    }

    /// Dedicated bounded 15 s RSS sampler (`Y6`/`P2-5`): feeds each fresh reading to `tick` once.
    fn schedule_memory_sample_timer(&mut self, cx: &mut Context<Self>) {
        if self.browsers.is_empty() {
            self.browser_mem_sample_task = None;
            return;
        }
        if self.browser_mem_sample_task.is_some() {
            return;
        }
        self.browser_mem_sample_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(15))
                .await;
            let mem_bytes = cx
                .background_executor()
                .spawn(async move { shared_host_memory_bytes() })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.browser_mem_sample_task = None;
                let now = Instant::now();
                let actions = pane.browser_lifecycle.tick(now, mem_bytes);
                pane.apply_lifecycle_actions(actions, now, None, cx);
                pane.schedule_lifecycle_timer(cx);
                pane.schedule_memory_sample_timer(cx);
            });
        }));
    }

    pub(super) fn on_browser_tab_hover(&mut self, id: u64, hovered: bool, cx: &mut Context<Self>) {
        if !hovered {
            if self.browser_hover.hovered_tab == Some(id) {
                self.dismiss_browser_tab_hover(cx);
            } else {
                self.browser_hover.hover_task.take_if(|(tid, _)| *tid == id);
            }
            if let Some(action) = self.browser_lifecycle.on_hover_leave(id) {
                self.apply_lifecycle_actions(vec![action], Instant::now(), None, cx);
            }
            return;
        }
        if self.browser_hover.hovered_tab != Some(id) {
            self.browser_hover.hovered_tab = Some(id);
            self.capture_browser_tab_thumbnail_async(id, cx);
            cx.notify();
        }
        if self.browser_lifecycle.state(id) != BrowserTabState::Frozen {
            return;
        }
        let delay = self.browser_lifecycle.policy().hover_prethaw_delay;
        self.browser_hover.hover_task = Some((
            id,
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |pane, cx| {
                    pane.browser_hover.hover_task = None;
                    if let Some(action) = pane.browser_lifecycle.on_hover_rest(id) {
                        pane.apply_lifecycle_actions(vec![action], Instant::now(), None, cx);
                    }
                });
            }),
        ));
    }

    pub(super) fn toggle_browser_tab_mute(&mut self, id: u64, cx: &mut Context<Self>) {
        let meta = self.state.read(cx).browser_tab_meta(id);
        let (was_muted, audible) = meta.map_or((false, false), |m| (m.muted, m.audible));
        let next_muted = !was_muted;
        if let Some(browser) = self.browsers.get(&id) {
            browser.update(cx, |b, cx| b.set_muted(next_muted, cx));
        }
        let patch = BrowserTabMetaPatch {
            muted: Some(next_muted),
            audible: next_muted.then_some(false),
            ..Default::default()
        };
        self.state
            .update(cx, |s, cx| s.apply_browser_tab_patch(id, patch, cx));
        let now = Instant::now();
        self.browser_lifecycle
            .set_audio_state(id, audible && !next_muted, next_muted, now);
        self.schedule_lifecycle_timer(cx);
        cx.notify();
    }
}
