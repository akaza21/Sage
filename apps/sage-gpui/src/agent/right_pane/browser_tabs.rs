//! Multi-tab browser lifecycle in the Agent right pane (`BP-0`, `d2`, `R4`):
//! single `BrowserTabLifecycle` owner driving Awake / Frozen / Unloaded / Waking transitions,
//! hover pre-thaw (frozen only), per-tab mute, and cached loopback dev-server discovery.

use std::collections::HashSet;
use std::time::Instant;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use gpui_component::Icon;
use gpui_kit_assets::IconName as AssetIcon;

use crate::browser::{
    BrowserPane, BrowserTabState, COMMON_DEV_PORTS, LifecycleAction, cached_local_dev_servers,
};
use crate::state::{BrowserTabMetaPatch, RightPaneLens};
use crate::theme::SagePalette;

use super::AgentRightPane;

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

impl AgentRightPane {
    pub(super) fn ensure_browser_tab(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<BrowserPane> {
        if let Some(browser) = self.browsers.get(&id) {
            browser.update(cx, |b, cx| {
                b.set_frozen(false, cx);
                b.set_visible(true, cx);
            });
            self.browser_lifecycle.mark_awake(id, Instant::now());
            return browser.clone();
        }
        let saved = self.state.read(cx).browser_tab_meta(id).cloned();
        let state = self.state.clone();
        let browser = cx.new(|cx| BrowserPane::new_for_tab(state, id, window, cx));
        self.browsers.insert(id, browser.clone());
        if let Some(meta) = saved {
            let muted = meta.muted;
            let history = meta.history;
            let cursor = meta.history_cursor;
            let saved_url = meta.url;
            browser.update(cx, |b, cx| {
                if !history.is_empty() {
                    b.restore_history(history, cursor);
                }
                if muted {
                    b.set_muted(true, cx);
                }
                if let Some(url) = saved_url {
                    b.load_url(url, window, cx);
                }
            });
        }
        self.browser_lifecycle.mark_awake(id, Instant::now());
        self.state.update(cx, |s, cx| {
            s.update_browser_tab_meta(id, None, None, Some(BrowserTabState::Awake), cx);
        });
        browser
    }

    pub(super) fn sync_browser_tabs_lifecycle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        let (pending_navs, tabs_snapshot, active_visible_id) = self.state.update(cx, |s, _| {
            let navs = std::mem::take(&mut s.pending_browser_navs);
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
            (navs, tabs, active)
        });
        let open_ids: HashSet<u64> = tabs_snapshot.iter().map(|(id, _, _)| *id).collect();
        self.browsers.retain(|id, _| open_ids.contains(id));
        self.browser_lifecycle.retain_ids(&open_ids);
        for &(id, audible, muted) in &tabs_snapshot {
            let initial = if self.browsers.contains_key(&id) {
                BrowserTabState::Awake
            } else {
                BrowserTabState::Unloaded
            };
            self.browser_lifecycle.register(id, initial);
            self.browser_lifecycle
                .set_audio_state(id, audible, muted, now);
        }
        for (id, url) in pending_navs {
            if !open_ids.contains(&id) {
                continue;
            }
            let browser = self.ensure_browser_tab(id, window, cx);
            browser.update(cx, |pane, cx| pane.load_url(url, window, cx));
        }
        let mut actions = self
            .browser_lifecycle
            .set_visible_tab(active_visible_id, now);
        let live_ids: Vec<u64> = self.browsers.keys().copied().collect();
        for id in live_ids {
            let vis = Some(id) == active_visible_id;
            if let Some(b) = self.browsers.get(&id) {
                b.update(cx, |pane, cx| pane.set_visible(vis, cx));
            }
        }
        actions.extend(self.browser_lifecycle.tick(now, 0));
        self.apply_lifecycle_actions(actions, now, Some(window), cx);
        self.schedule_lifecycle_timer(cx);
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
                        self.state.update(cx, |s, cx| {
                            s.update_browser_tab_meta(
                                id,
                                None,
                                None,
                                Some(BrowserTabState::Awake),
                                cx,
                            );
                        });
                        changed = true;
                    } else if let Some(win) = window.as_deref_mut() {
                        let _ = self.ensure_browser_tab(id, win, cx);
                        changed = true;
                    }
                }
                LifecycleAction::Freeze(id) => {
                    if let Some(browser) = self.browsers.get(&id) {
                        browser.update(cx, |b, cx| b.set_frozen(true, cx));
                    }
                    self.state.update(cx, |s, cx| {
                        s.update_browser_tab_meta(
                            id,
                            None,
                            None,
                            Some(BrowserTabState::Frozen),
                            cx,
                        );
                    });
                    changed = true;
                }
                LifecycleAction::Unload(id) => {
                    if let Some(browser) = self.browsers.remove(&id) {
                        let (url, title, history) = {
                            let b = browser.read(cx);
                            (
                                b.current_url().map(str::to_owned),
                                b.tab_title().map(str::to_owned),
                                b.history_snapshot(),
                            )
                        };
                        self.state.update(cx, |s, cx| {
                            s.apply_browser_tab_patch(
                                id,
                                BrowserTabMetaPatch {
                                    url,
                                    title,
                                    history: Some(history),
                                    audible: Some(false),
                                    muted: None,
                                    loading: Some(false),
                                    lifecycle_state: Some(BrowserTabState::Unloaded),
                                },
                                cx,
                            );
                        });
                        changed = true;
                    } else {
                        self.state.update(cx, |s, cx| {
                            s.update_browser_tab_meta(
                                id,
                                None,
                                None,
                                Some(BrowserTabState::Unloaded),
                                cx,
                            );
                        });
                    }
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
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |pane, cx| {
                pane.browser_lifecycle_task = None;
                let now = Instant::now().max(deadline);
                let actions = pane.browser_lifecycle.tick(now, 0);
                pane.apply_lifecycle_actions(actions, now, None, cx);
                pane.schedule_lifecycle_timer(cx);
            });
        });
        self.browser_lifecycle_task = Some((deadline, task));
    }

    pub(super) fn on_browser_tab_hover(&mut self, id: u64, hovered: bool, cx: &mut Context<Self>) {
        if !hovered {
            if self
                .browser_hover_task
                .as_ref()
                .is_some_and(|(tid, _)| *tid == id)
            {
                self.browser_hover_task = None;
            }
            return;
        }
        if self.browser_lifecycle.state(id) != BrowserTabState::Frozen {
            return;
        }
        let delay = self.browser_lifecycle.policy().hover_prethaw_delay;
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |pane, cx| {
                pane.browser_hover_task = None;
                if let Some(action) = pane.browser_lifecycle.on_hover_rest(id) {
                    pane.apply_lifecycle_actions(vec![action], Instant::now(), None, cx);
                }
            });
        });
        self.browser_hover_task = Some((id, task));
    }

    pub(super) fn toggle_browser_tab_mute(&mut self, id: u64, cx: &mut Context<Self>) {
        let next_muted = !self
            .state
            .read(cx)
            .browser_tab_meta(id)
            .is_some_and(|m| m.muted);
        if let Some(browser) = self.browsers.get(&id) {
            browser.update(cx, |b, cx| b.set_muted(next_muted, cx));
        }
        let now = Instant::now();
        let audible = self
            .state
            .read(cx)
            .browser_tab_meta(id)
            .is_some_and(|m| m.audible);
        self.state.update(cx, |s, cx| {
            s.apply_browser_tab_patch(
                id,
                BrowserTabMetaPatch {
                    muted: Some(next_muted),
                    audible: next_muted.then_some(false),
                    ..Default::default()
                },
                cx,
            );
        });
        self.browser_lifecycle
            .set_audio_state(id, audible && !next_muted, next_muted, now);
        self.schedule_lifecycle_timer(cx);
        cx.notify();
    }

    pub(super) fn open_browser_url(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab_id = self
            .state
            .update(cx, |s, cx| s.open_or_focus_browser_url(url, cx));
        if tab_id.is_some() {
            self.sync_browser_tabs_lifecycle(window, cx);
        }
        cx.notify();
    }

    pub(super) fn probe_dev_servers_async(&mut self, cx: &mut Context<Self>) {
        if self.dev_probe_task.is_some() {
            return;
        }
        self.dev_probe_task = Some(cx.spawn(async move |this, cx| {
            let ports = cx
                .background_executor()
                .spawn(async { cached_local_dev_servers(COMMON_DEV_PORTS, false) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.dev_probe_task = None;
                if pane.detected_dev_ports != ports {
                    pane.detected_dev_ports = ports;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn browser_label_for_tab(
        &self,
        meta: &crate::state::BrowserTabMeta,
        cx: &Context<Self>,
    ) -> String {
        let live_title = self
            .browsers
            .get(&meta.id)
            .and_then(|b| b.read(cx).tab_title().map(str::to_owned));
        if let Some(t) = live_title.or_else(|| meta.title.clone())
            && !t.trim().is_empty()
        {
            return t;
        }
        let live_url = self
            .browsers
            .get(&meta.id)
            .and_then(|b| b.read(cx).current_url().map(str::to_owned))
            .or_else(|| meta.url.clone());
        if let Some(u) = live_url
            && let Ok(parsed) = url::Url::parse(&u)
            && let Some(host) = parsed.host_str()
        {
            return match parsed.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_owned(),
            };
        }
        "Browser".to_owned()
    }
}
