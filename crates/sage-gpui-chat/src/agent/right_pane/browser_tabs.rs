//! Multi-tab browser lifecycle in the Agent right pane (`BP-0`, `d2`, `R4`):
//! single `BrowserTabLifecycle` owner driving Awake / Frozen / Unloaded / Waking transitions,
//! hover pre-thaw (frozen only), per-tab mute, and cached loopback dev-server discovery.

mod keep_alive;
mod lifecycle_bridge;
mod pinned_ux;

pub(super) use pinned_ux::RailHoverPrewarmState;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, Entity, Window};
use sage_domain::chat::WorkbenchWindowMode;

use sage_gpui_core::browser::{
    BrowserPane, BrowserTabState, LifecycleAction, shared_host_memory_bytes,
};
use sage_gpui_core::state::{BrowserTabMetaPatch, RightPaneLens};

use super::AgentRightPane;

const TAB_HOVER_PRETHAW_MAX_DURATION: Duration = Duration::from_secs(15);

impl AgentRightPane {
    pub(super) fn mount_browser_tab(
        &mut self,
        id: u64,
        autoload_saved_url: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BrowserPane> {
        let now = Instant::now();
        let meta = self.state.read(cx).browser_tab_meta(id);
        let is_muted = meta.is_some_and(|meta| meta.muted);
        let saved_url = meta
            .and_then(|meta| meta.url.clone())
            .filter(|_| autoload_saved_url);
        let browser = if let Some(browser) = self.browsers.get(&id) {
            browser.clone()
        } else {
            let state = self.state.clone();
            let browser = cx.new(|cx| BrowserPane::new_for_tab(state, id, window, cx));
            self.state
                .update(cx, |s, _| s.browser_panes.register(id, browser.downgrade()));
            self.browsers.insert(id, browser.clone());
            if is_muted {
                browser.update(cx, |pane, cx| pane.set_muted(true, cx));
            }
            browser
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
        let minimized = sage_acp_core::visibility::is_window_minimized();
        let (navs, unloads, tabs, active, hover_sig, pinned_rev) =
            self.state.update(cx, |state, _| {
                let in_agent = state.window_mode == WorkbenchWindowMode::Agent
                    && state.right_pane_open
                    && !state.is_covered()
                    && !minimized;
                let active = match state.right_pane_lens {
                    RightPaneLens::Browser(id) if in_agent => Some(id),
                    _ => None,
                };
                let hover_sig = (
                    in_agent,
                    state.active_chat_id.clone(),
                    state.right_pane_lens,
                    active.and_then(|id| state.browser_tab_meta(id)?.url.clone()),
                );
                (
                    std::mem::take(&mut state.pending_browser_navs),
                    state.take_pending_browser_unloads(),
                    state.browser_tabs.clone(),
                    active,
                    hover_sig,
                    state.pinned_apps_rev,
                )
            });
        if self.browser_hover.last_context_sig.as_ref() != Some(&hover_sig) {
            self.browser_hover.last_context_sig = Some(hover_sig);
            self.dismiss_browser_tab_hover(cx);
        }
        // W7 (P2-5) / #1439: route crash/stop/teardown unloads through mark_unloaded + full teardown.
        for dead_id in unloads {
            self.browser_lifecycle.mark_unloaded(dead_id);
            if Some(dead_id) != active
                && let Some(browser) = self.browsers.remove(&dead_id)
            {
                self.teardown_and_unregister_browser(dead_id, browser, cx);
            }
        }
        let open_ids: HashSet<u64> = tabs.iter().map(|tab| tab.id).collect();
        let projects = keep_alive::distinct_tab_projects(&tabs);
        let lifecycle = &mut self.browser_lifecycle;
        if !tabs.is_empty() && lifecycle.begin_keep_alive_refresh(pinned_rev, &projects) {
            let runtime = self.state.read(cx).runtime.clone();
            cx.spawn(async move |this, cx| {
                let rules = cx.background_spawn(async move {
                    keep_alive::load_keep_alive_rules(&runtime, &projects)
                });
                let rules = rules.await;
                let _ = this.update(cx, |pane, cx| {
                    pane.browser_lifecycle
                        .apply_keep_alive_rules(pinned_rev, rules);
                    cx.notify();
                });
            })
            .detach();
        }
        self.sync_browser_tab_bounds_and_evict_closed(&open_ids, cx);
        if self.browser_hover.last_active_tab != active {
            let left = std::mem::replace(&mut self.browser_hover.last_active_tab, active);
            if let Some(left) = left.filter(|id| open_ids.contains(id)) {
                self.capture_browser_tab_thumbnail_async(left, cx);
            }
        }
        let drop_ids: Vec<u64> = self
            .browsers
            .keys()
            .copied()
            .filter(|id| {
                !open_ids.contains(id)
                    || (Some(*id) != active
                        && self.browser_lifecycle.state(*id) == BrowserTabState::Unloaded)
            })
            .collect();
        for id in drop_ids {
            if let Some(browser) = self.browsers.remove(&id) {
                self.teardown_and_unregister_browser(id, browser, cx);
            }
        }
        let protections: Vec<(u64, bool, bool)> = tabs
            .iter()
            .map(|tab| {
                let (downloads, automation) = self.tab_activity_protections(tab.id, cx);
                (tab.id, downloads, automation)
            })
            .collect();
        let lifecycle = &mut self.browser_lifecycle;
        lifecycle.retain_ids(&open_ids);
        for (tab, &(_, downloads, automation)) in tabs.iter().zip(&protections) {
            let state = if self.browsers.contains_key(&tab.id) {
                BrowserTabState::Awake
            } else {
                BrowserTabState::Unloaded
            };
            lifecycle.register(tab.id, state);
            lifecycle.set_audio_state(tab.id, tab.audible, tab.muted, now);
            lifecycle.set_activity_protections(tab.id, downloads, automation, now);
        }
        let addresses: Vec<_> = tabs.iter().map(keep_alive::comparable_address).collect();
        let compared = tabs.iter().zip(&addresses).map(|(tab, (url, origin))| {
            let project = tab.project_id.as_deref();
            (tab.id, project, url.as_deref(), origin.as_deref())
        });
        let compared: Vec<_> = compared.collect();
        let pinned = tabs
            .iter()
            .filter_map(|tab| Some((tab.id, tab.pinned_app_id.as_deref()?)));
        let pinned: Vec<_> = pinned.collect();
        lifecycle.resolve_keep_alive_tabs_with_pinned(&compared, &pinned);
        for (id, url) in navs {
            if open_ids.contains(&id) {
                let b = self.mount_browser_tab(id, false, window, cx);
                b.update(cx, |pane, cx| pane.load_url(url, window, cx));
            }
        }
        let mut actions = self.browser_lifecycle.set_visible_tab(active, now);
        for (&id, browser) in &self.browsers {
            browser.update(cx, |pane, cx| pane.set_visible(Some(id) == active, cx));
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
                    self.suspend_browser_tab_attachment(id, cx);
                    self.set_tab_state(id, BrowserTabState::Frozen, cx);
                    changed = true;
                }
                LifecycleAction::Unload(id) => {
                    self.capture_browser_tab_thumbnail_async(id, cx);
                    let mut patch = BrowserTabMetaPatch {
                        lifecycle_state: Some(BrowserTabState::Unloaded),
                        ..Default::default()
                    };
                    if let Some(browser) = self.browsers.remove(&id) {
                        let b = browser.read(cx);
                        changed = true;
                        patch.url = b.current_url().map(str::to_owned);
                        patch.title = b.tab_title();
                        patch.audible = Some(false);
                        patch.loading = Some(false);
                        self.teardown_and_unregister_browser(id, browser, cx);
                    } else {
                        self.unload_browser_tab_attachment(id, cx);
                    }
                    self.state
                        .update(cx, |s, cx| s.apply_browser_tab_patch(id, patch, cx));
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
        let scheduled = self.browser_lifecycle_task.as_ref();
        if scheduled.is_some_and(|(scheduled, _)| *scheduled == deadline) {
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
                .background_spawn(async { shared_host_memory_bytes() })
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
                let prethawed = this
                    .update(cx, |pane, cx| {
                        if let Some(action) = pane.browser_lifecycle.on_hover_rest(id) {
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
                    .timer(TAB_HOVER_PRETHAW_MAX_DURATION)
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    pane.browser_hover.hover_task.take_if(|(tid, _)| *tid == id);
                    if let Some(action) = pane.browser_lifecycle.on_hover_leave(id) {
                        pane.apply_lifecycle_actions(vec![action], Instant::now(), None, cx);
                    }
                });
            }),
        ));
    }

    pub(super) fn toggle_browser_tab_mute(&mut self, id: u64, cx: &mut Context<Self>) {
        let meta = self.state.read(cx).browser_tab_meta(id);
        let audible = meta.is_some_and(|meta| meta.audible);
        let next_muted = !meta.is_some_and(|meta| meta.muted);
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
