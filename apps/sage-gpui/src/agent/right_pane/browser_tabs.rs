//! Multi-tab browser lifecycle in the Agent right pane (`BP-0`, `d2`, `R4`):
//! single `BrowserTabLifecycle` owner driving Awake / Frozen / Unloaded / Waking transitions,
//! hover pre-thaw (frozen only), per-tab mute, and cached loopback dev-server discovery.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use gpui_component::Icon;
use gpui_kit_assets::IconName as AssetIcon;

use crate::browser::{BrowserPane, BrowserTabState, LifecycleAction, shared_host_memory_bytes};
use crate::state::{BrowserTabMetaPatch, RightPaneLens};
use crate::theme::SagePalette;

use super::AgentRightPane;

pub(super) fn render_hidden_project_audio_btn(
    ids: Vec<u64>,
    ent_mute: Entity<AgentRightPane>,
    p: &SagePalette,
) -> AnyElement {
    use gpui_component::Sizable as _;
    use gpui_component::button::{Button, ButtonVariants as _};
    Button::new("rp-hidden-project-audio")
        .debug_selector(|| "rp-hidden-project-audio".into())
        .ghost()
        .xsmall()
        .compact()
        .icon(AssetIcon::Volume2)
        .tooltip("Audio playing in another project — click to mute")
        .text_color(p.accent)
        .on_click(move |_, _, cx| {
            ent_mute.update(cx, |pane, cx| {
                for tid in &ids {
                    pane.toggle_browser_tab_mute(*tid, cx);
                }
            });
        })
        .into_any_element()
}

pub(super) fn render_browser_audio_btn(
    bid: u64,
    muted: bool,
    ent_mute: Entity<AgentRightPane>,
    p: &SagePalette,
) -> AnyElement {
    let dbg_audio = format!("rp-tab-browser-{bid}-audio");
    div()
        .id(SharedString::from(dbg_audio.clone()))
        .debug_selector(move || dbg_audio.clone())
        .size(px(16.0))
        .rounded(px(4.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(|h| h.bg(p.fill_soft))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            ent_mute.update(cx, |pane, cx| pane.toggle_browser_tab_mute(bid, cx));
        })
        .child(
            Icon::new(if muted {
                AssetIcon::VolumeX
            } else {
                AssetIcon::Volume2
            })
            .size(px(11.0))
            .text_color(if muted { p.text_muted } else { p.accent }),
        )
        .into_any_element()
}

const CRASH_RELAUNCH_BACKOFF: Duration = Duration::from_secs(5);

impl AgentRightPane {
    pub(super) fn ensure_browser_tab(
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
        let lc_state = self.browser_lifecycle.state(id);
        let in_backoff = self
            .browser_crash_backoff
            .get(&id)
            .is_some_and(|t| now.saturating_duration_since(*t) < CRASH_RELAUNCH_BACKOFF);
        let needs_wake = browser.read(cx).is_idle()
            && matches!(
                lc_state,
                BrowserTabState::Unloaded | BrowserTabState::Waking
            )
            && !in_backoff;
        browser.update(cx, |b, cx| {
            b.set_frozen(false, cx);
            b.set_visible(true, cx);
            if needs_wake && let Some(url) = saved_url {
                b.load_url(url, window, cx);
            }
        });
        if needs_wake {
            self.browser_crash_backoff.remove(&id);
        }
        if !in_backoff && lc_state != BrowserTabState::Awake {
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
            if Some(dead_id) == active_visible_id {
                self.browser_crash_backoff.insert(dead_id, now);
            } else {
                self.browsers.remove(&dead_id);
            }
        }
        let open_ids: HashSet<u64> = tabs_snapshot.iter().map(|(id, _, _)| *id).collect();
        self.browser_crash_backoff
            .retain(|id, _| open_ids.contains(id));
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
                let b = self.ensure_browser_tab(id, false, window, cx);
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
                        let _ = self.ensure_browser_tab(id, true, win, cx);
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
                        patch.title = b.tab_title().map(str::to_owned);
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
            self.browser_hover_task.take_if(|(tid, _)| *tid == id);
            if let Some(action) = self.browser_lifecycle.on_hover_leave(id) {
                self.apply_lifecycle_actions(vec![action], Instant::now(), None, cx);
            }
            return;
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
            .and_then(|b| b.tab_title().map(str::to_owned))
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
