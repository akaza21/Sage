//! Multi-tab browser lifecycle in the Agent right pane (`BP-0`, `d2`, `R4`):
//! single `BrowserTabLifecycle` owner driving Awake / Frozen / Unloaded / Waking transitions,
//! hover pre-thaw (frozen only), per-tab mute, and cached loopback dev-server discovery.

use std::collections::HashSet;
use std::time::Instant;

use gpui::{AppContext as _, Context, Entity, Window};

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
        browser.update(cx, |b, cx| {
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
        let (pending_navs, pending_unloads, tabs_snapshot, active_visible_id) =
            self.state.update(cx, |s, _| {
                let navs = std::mem::take(&mut s.pending_browser_navs);
                let unloads = s.take_pending_browser_unloads();
                let tabs: Vec<(u64, bool, bool)> = s
                    .browser_tabs
                    .iter()
                    .map(|t| (t.id, t.audible, t.muted))
                    .collect();
                let active = (s.window_mode == sage_domain::chat::WorkbenchWindowMode::Agent
                    && s.right_pane_open)
                    .then_some(s.right_pane_lens)
                    .and_then(|l| match l {
                        RightPaneLens::Browser(id) => Some(id),
                        _ => None,
                    });
                (navs, unloads, tabs, active)
            });
        // W7 (P2-5): route crash/stop/teardown unloads through BrowserTabLifecycle::mark_unloaded.
        // Keep the active visible pane mounted (e.g. Fallback or Stopped UI) so it never loops;
        // drop hidden unloaded panes so re-selecting them wakes cleanly from meta.url.
        for dead_id in pending_unloads {
            self.browser_lifecycle.mark_unloaded(dead_id);
            if Some(dead_id) != active_visible_id {
                self.browsers.remove(&dead_id);
            }
        }
        let open_ids: HashSet<u64> = tabs_snapshot.iter().map(|(id, _, _)| *id).collect();
        self.browsers.retain(|id, _| {
            open_ids.contains(id)
                && (Some(*id) == active_visible_id
                    || self.browser_lifecycle.state(*id) != BrowserTabState::Unloaded)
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
        for (id, url) in pending_navs {
            if open_ids.contains(&id) {
                let b = self.mount_browser_tab(id, false, window, cx);
                b.update(cx, |pane, cx| pane.load_url(url, window, cx));
            }
        }
        let mut actions = self
            .browser_lifecycle
            .set_visible_tab(active_visible_id, now);
        for id in self.browsers.keys().copied().collect::<Vec<_>>() {
            if let Some(b) = self.browsers.get(&id) {
                b.update(cx, |pane, cx| {
                    pane.set_visible(Some(id) == active_visible_id, cx)
                });
            }
        }
        // Y6 (P2-5): never reuse a stale RSS reading on every render — pass `0` here and apply
        // fresh RSS samples exactly once from the dedicated bounded `schedule_memory_sample_timer`.
        actions.extend(self.browser_lifecycle.tick(now, 0));
        self.apply_lifecycle_actions(actions, now, Some(window), cx);
        self.schedule_lifecycle_timer(cx);
        self.schedule_memory_sample_timer(cx);
    }

    fn set_tab_state(&self, id: u64, st: BrowserTabState, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.apply_browser_tab_patch(
                id,
                BrowserTabMetaPatch {
                    lifecycle_state: Some(st),
                    ..Default::default()
                },
                cx,
            )
        });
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
                    if from_frozen && let Some(browser) = self.browsers.get(&id) {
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
                    if let Some(browser) = self.browsers.get(&id) {
                        browser.update(cx, |b, cx| b.set_frozen(true, cx));
                    }
                    self.set_tab_state(id, BrowserTabState::Frozen, cx);
                    changed = true;
                }
                LifecycleAction::Unload(id) => {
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
                .timer(std::time::Duration::from_secs(15))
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
            if self.hovered_browser_tab == Some(id) {
                self.hovered_browser_tab = None;
                cx.notify();
            }
            self.browser_hover_task.take_if(|(tid, _)| *tid == id);
            if let Some(action) = self.browser_lifecycle.on_hover_leave(id) {
                self.apply_lifecycle_actions(vec![action], Instant::now(), None, cx);
            }
            return;
        }
        if self.hovered_browser_tab != Some(id) {
            self.hovered_browser_tab = Some(id);
            cx.notify();
        }
        if self.browser_lifecycle.state(id) != BrowserTabState::Frozen {
            return;
        }
        let delay = self.browser_lifecycle.policy().hover_prethaw_delay;
        self.browser_hover_task = Some((
            id,
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update(cx, |pane, cx| {
                    pane.browser_hover_task = None;
                    if let Some(action) = pane.browser_lifecycle.on_hover_rest(id) {
                        pane.apply_lifecycle_actions(vec![action], Instant::now(), None, cx);
                    }
                });
            }),
        ));
    }

    pub(super) fn toggle_browser_tab_pin(&mut self, id: u64, url: String, cx: &mut Context<Self>) {
        let title = self
            .state
            .read(cx)
            .browser_tab_meta(id)
            .and_then(|m| m.title.clone());
        if let Some(browser) = self.browsers.get(&id) {
            browser.update(cx, |b, cx| b.toggle_pin_current_url(title, url, cx));
        } else {
            let runtime = self.state.read(cx).runtime.clone();
            let pid = self
                .state
                .read(cx)
                .active_project
                .as_ref()
                .map(|p| p.id.clone());
            let label = title.unwrap_or_else(|| crate::browser::format_display_url(&url, false));
            cx.spawn(async move |this, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move { runtime.add_pinned_app(&label, &url, pid.as_deref()) })
                    .await;
                let _ = this.update(cx, |pane, cx| {
                    pane.state.update(cx, |s, cx| {
                        if res.is_ok() {
                            s.rail_revision = s.rail_revision.wrapping_add(1);
                            s.push_toast("Pinned web app saved.", false);
                        } else if let Err(err) = res {
                            s.push_toast(format!("Could not pin app: {err}"), true);
                        }
                        cx.notify();
                    });
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn toggle_browser_tab_mute(&mut self, id: u64, cx: &mut Context<Self>) {
        let (was_muted, audible) = self
            .state
            .read(cx)
            .browser_tab_meta(id)
            .map_or((false, false), |m| (m.muted, m.audible));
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
        self.browser_lifecycle.set_audio_state(
            id,
            audible && !next_muted,
            next_muted,
            Instant::now(),
        );
        self.schedule_lifecycle_timer(cx);
        cx.notify();
    }

    pub(super) fn browser_label_for_tab(
        &self,
        meta: &crate::state::BrowserTabMeta,
        cx: &Context<Self>,
    ) -> String {
        let pane = self.browsers.get(&meta.id).map(|b| b.read(cx));
        if let Some(t) = pane
            .and_then(|b| b.tab_title())
            .or_else(|| meta.title.clone())
            .filter(|t| !t.trim().is_empty())
        {
            return t;
        }
        pane.and_then(|b| b.current_url().map(str::to_owned))
            .or_else(|| meta.url.clone())
            .and_then(|u| url::Url::parse(&u).ok())
            .and_then(|p| {
                let h = p.host_str()?;
                Some(
                    p.port()
                        .map_or_else(|| h.to_owned(), |port| format!("{h}:{port}")),
                )
            })
            .unwrap_or_else(|| "Browser".to_owned())
    }
}
