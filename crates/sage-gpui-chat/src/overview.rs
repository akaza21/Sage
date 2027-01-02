//! `Overview` in the lower half of the Agent sidebar (`Ctrl+Alt+O`; open on launch per
//! `Settings -> Chats`): goal, tasks, quick surfaces, subagents, background tasks, artifacts,
//! referenced threads and source control scroll above the usage that is left.

use std::collections::HashSet;
use std::time::Duration;

use gpui::{
    ClickEvent, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessBrand;
use sage_host_protocol::id::HostId;
use sage_workbench_store::UiTheme;

use super::overview_git::{render_artifacts_section, render_referenced_threads_section};
use super::overview_git_section::render_git_section;
use super::overview_goal::render_goal_section;
use super::overview_model::OverviewModel;
use super::overview_sections::{render_bg_tasks_section, render_subagents_section};
use super::overview_tasks::{render_surfaces, render_tasks_stepper};
use crate::agent::{focusable_row, render_context_ring};
use sage_gpui_core::popover::PopoverDismissRegistry;
use sage_gpui_core::state::{MAX_CACHED_DELEGATION_PARENTS, WorkbenchState};
use sage_gpui_core::surface_shared::quota_ring::{
    render_quota_ring, render_usage_card, toggle_usage_card, usage_card_id,
};
use sage_gpui_core::surface_shared::usage_popover::USAGE_CARD_W;
use sage_gpui_core::theme::{DarkThemePreset, SagePalette, ui_px};
use sage_gpui_core::ui::{
    ComputerStatus, Labeled as _, fold_icon, follow_keyboard, host_icon_for, tinted_icon, words,
};

pub const OVERVIEW_HEADING_H: f32 = 34.0;
pub const OVERVIEW_MIN_H: f32 = 192.0;
const USAGE_AGE_CHECK: Duration = Duration::from_secs(60);

#[derive(PartialEq)]
struct Shown {
    look: (UiTheme, DarkThemePreset),
    host_id: HostId,
    connection: ComputerStatus,
    computer: SharedString,
    chat_id: Option<String>,
    model: Option<OverviewModel>,
}

impl Shown {
    fn new(state: &WorkbenchState) -> Self {
        let host_id = state.active_host_id();
        Self {
            look: (state.theme, state.dark_preset),
            host_id,
            connection: ComputerStatus::of_host(state, &host_id, &state.palette()),
            computer: state.host_display_name(&host_id).into(),
            chat_id: state.active_chat_id.clone(),
            model: state
                .overview_visible()
                .then(|| OverviewModel::collect(state)),
        }
    }
}

pub struct OverviewPanel {
    state: Entity<WorkbenchState>,
    shown: Shown,
    open_usage: Option<HarnessBrand>,
    expanded_repos: HashSet<String>,
    thread_chats: (HostId, Vec<String>),
    focus: FocusHandle,
    card_focus: FocusHandle,
    focus_before_card: Option<FocusHandle>,
    scroll: ScrollHandle,
    _usage_age: Task<()>,
    _subscription: Subscription,
}

impl OverviewPanel {
    pub fn new(state: Entity<WorkbenchState>, cx: &mut Context<Self>) -> Self {
        Self {
            shown: Shown::new(state.read(cx)),
            open_usage: None,
            expanded_repos: HashSet::new(),
            thread_chats: (HostId::Local, Vec::new()),
            focus: cx.focus_handle(),
            card_focus: cx.focus_handle(),
            focus_before_card: None,
            scroll: ScrollHandle::new(),
            _usage_age: cx.spawn(async move |this, cx| {
                while this.update(cx, Self::refresh).is_ok() {
                    cx.background_executor().timer(USAGE_AGE_CHECK).await;
                }
            }),
            _subscription: cx.observe(&state, |this, _, cx| {
                this.load_thread_subagents(cx);
                this.load_artifacts(cx);
                this.refresh(cx);
            }),
            state,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if state.window_mode != WorkbenchWindowMode::Agent {
            return;
        }
        let shown = Shown::new(state);
        if shown == self.shown {
            return;
        }
        let prev = self
            .shown
            .model
            .as_ref()
            .and_then(|m| m.git.project_id.as_deref());
        let next = shown
            .model
            .as_ref()
            .and_then(|m| m.git.project_id.as_deref());
        if prev != next {
            self.expanded_repos.clear();
        }
        self.shown = shown;
        if self.shown.model.is_none()
            && let Some(brand) = self.open_usage.take()
        {
            PopoverDismissRegistry::unregister(&usage_card_id(brand), cx);
        }
        cx.notify();
    }

    fn load_thread_subagents(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let active_host = state.active_host_id();
        let Some(thread) = (state.active_chat_id.as_deref())
            .filter(|_| state.overview_visible())
            .and_then(|chat_id| state.thread_of_chat(chat_id))
        else {
            return;
        };
        let same_host: Vec<(String, String)> = thread
            .chat_ids
            .iter()
            .filter(|id| thread.host_id_for_chat(id) == active_host)
            .take(MAX_CACHED_DELEGATION_PARENTS / 2)
            .map(|id| (thread.project_id_for_chat(id).to_owned(), id.clone()))
            .collect();
        let key: Vec<String> = same_host.iter().map(|(_, id)| id.clone()).collect();
        if self.thread_chats.0 == active_host && self.thread_chats.1 == key {
            return;
        }
        self.thread_chats = (active_host, key);
        self.state.update(cx, |state, cx| {
            for (project_id, chat_id) in &same_host {
                state.ensure_delegated_subthreads_loaded(project_id, chat_id, cx);
            }
        });
    }

    fn load_artifacts(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let is_loaded =
            (state.active_chat_id.as_ref()).is_some_and(|chat| state.chat_pages.contains_key(chat));
        if is_loaded && state.overview_visible() {
            (self.state).update(cx, WorkbenchState::sync_overview_db_artifacts_async);
        }
    }

    fn toggle_repo(&mut self, root_id: String, cx: &mut Context<Self>) {
        if !self.expanded_repos.remove(&root_id) {
            self.expanded_repos.insert(root_id);
        }
        cx.notify();
    }

    pub(crate) fn give_up_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.contains_focused(window, cx) {
            window.blur(cx);
        }
    }

    fn render_heading(&self, palette: SagePalette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let open = self.shown.model.is_some();
        let host_icon = host_icon_for(&self.shown.host_id);
        let computer = h_flex()
            .min_w_0()
            .px(px(6.0))
            .h(px(20.0))
            .gap(px(4.0))
            .rounded(px(5.0))
            .bg(palette.row_hover)
            .child(tinted_icon(host_icon, 11.0, palette.text_dim).flex_shrink_0())
            .child(
                words(10.5, palette.text_muted, self.shown.computer.clone())
                    .min_w_0()
                    .truncate(),
            )
            .when(self.shown.host_id.is_remote(), |el| {
                let status = &self.shown.connection;
                let status = status.mark_with_words("overview-computer", 10.5, &palette);
                el.child(status.max_w(ui_px(105.0)))
            });
        focusable_row("overview-heading", &palette)
            .h(px(OVERVIEW_HEADING_H))
            .px(px(8.0))
            .gap(px(7.0))
            .rounded(px(6.0))
            .role(Role::Button)
            .aria_label("Overview")
            .aria_expanded(open)
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| state.toggle_overview(cx));
            }))
            .child(tinted_icon(fold_icon(open), 12.0, palette.text_muted).flex_shrink_0())
            .child(
                words(12.5, palette.text_muted, "Overview")
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(computer)
    }

    fn render_usage(
        &self,
        model: &OverviewModel,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let context = model.context_used.as_ref();
        if model.usage.is_empty() && context.is_none() {
            return None;
        }
        let rings = model.usage.iter().map(|quota| {
            let brand = quota.brand;
            render_quota_ring(quota, true, self.open_usage == Some(brand), palette)
                .debug_selector(move || format!("overview-usage-{brand:?}"))
                .on_click(cx.listener(move |this, click: &ClickEvent, window, cx| {
                    toggle_usage_card(&mut this.open_usage, brand, &this.state, window, cx);
                    if click.is_keyboard() && this.open_usage.is_some() {
                        this.focus_before_card = window.focused(cx);
                        window.focus(&this.card_focus, cx);
                    }
                    cx.notify();
                }))
        });
        let context = context.map(|used| {
            let label = format!("This chat has used {}% of its context", used.pct);
            h_flex()
                .id("overview-chat-context")
                .debug_selector(|| "overview-chat-context".into())
                .labeled(format!("{label} ({} tokens)", used.tokens))
                .gap(px(6.0))
                .child("This chat")
                .child(render_context_ring(used.pct, palette))
        });
        Some(
            v_flex()
                .debug_selector(|| "overview-usage".into())
                .flex_shrink_0()
                .px(px(8.0))
                .pt(px(7.0))
                .pb(px(4.0))
                .gap(px(3.0))
                .border_t_1()
                .border_color(palette.hairline)
                .child(
                    h_flex()
                        .px(px(4.0))
                        .justify_between()
                        .text_size(ui_px(11.0))
                        .text_color(palette.text_muted)
                        .child(if model.usage.is_empty() {
                            "Context used"
                        } else {
                            "Usage left"
                        })
                        .children(context),
                )
                .child(h_flex().flex_wrap().gap(px(2.0)).children(rings)),
        )
    }

    fn render_sections(
        &self,
        model: &OverviewModel,
        palette: SagePalette,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let state = &self.state;
        let sections = v_flex()
            .flex_shrink_0()
            .children((model.goal.as_ref()).map(|goal| render_goal_section(state, goal, palette)))
            .children(render_tasks_stepper(state, model, palette))
            .child(render_surfaces(state, model, palette, cx))
            .children(render_subagents_section(
                state,
                self.shown.chat_id.as_deref(),
                &model.subagents,
                &self.shown.computer,
                (self.shown.host_id.is_remote()).then_some(&self.shown.connection),
                palette,
            ))
            .children(render_bg_tasks_section(state, &model.bg_tasks, palette))
            .children(render_artifacts_section(
                state,
                &model.artifact_rows,
                model.artifact_count,
                palette,
            ))
            .children(render_referenced_threads_section(
                state,
                &model.referenced_threads,
                palette,
            ))
            .child({
                let panel = cx.entity().downgrade();
                render_git_section(
                    state,
                    &model.git,
                    &self.expanded_repos,
                    palette,
                    move |root_id, cx| {
                        let _ = panel.update(cx, |p, cx| p.toggle_repo(root_id, cx));
                    },
                )
            });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(follow_keyboard(
                v_flex().size_full().child(sections),
                "overview-scroll-body",
                &self.scroll,
            ))
            .child(Scrollbar::vertical(&self.scroll))
    }
}

impl Render for OverviewPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.open_usage.is_none()
            && let Some(before) = self.focus_before_card.take()
            && self.card_focus.contains_focused(window, cx)
        {
            window.focus(&before, cx);
        }
        let state = self.state.read(cx);
        let palette = state.palette();
        let window_w = f32::from(window.viewport_size().width);
        let (sidebar_w, _) = state.resolve_agent_layout_with_overrides(window_w, None, None);
        let card = self.open_usage.map(|brand| {
            let gap = (window_w - sidebar_w - USAGE_CARD_W - 4.0).min(4.0);
            let anchor = div()
                .absolute()
                .bottom(px(8.0))
                .left_full()
                .ml(px(gap))
                .track_focus(&self.card_focus);
            render_usage_card(
                brand,
                &self.state,
                anchor,
                |this: &mut Self| &mut this.open_usage,
                cx,
            )
        });
        v_flex()
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .pl(px(8.0))
            .child(self.render_heading(palette, cx))
            .when_some(self.shown.model.as_ref(), |panel, model| {
                panel
                    .debug_selector(|| "overview-panel".into())
                    .child(self.render_sections(model, palette, cx))
                    .children(self.render_usage(model, palette, cx))
            })
            .children(card)
    }
}
