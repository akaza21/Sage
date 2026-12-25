//! `Overview` in the lower half of the Agent sidebar (`Ctrl+Alt+O`; open on launch per
//! `Settings -> Chats`): goal, tasks, quick surfaces, subagents, background tasks, artifacts,
//! referenced threads and source control scroll above the usage that is left.

use std::time::Duration;

use gpui::{
    ClickEvent, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessBrand;
use sage_workbench_store::UiTheme;

use super::overview_git::{render_artifacts_section, render_referenced_threads_section};
use super::overview_git_section::render_git_section;
use super::overview_goal::render_goal_section;
use super::overview_model::OverviewModel;
use super::overview_sections::{render_bg_tasks_section, render_subagents_section};
use super::overview_tasks::{render_surfaces, render_tasks_stepper};
use crate::agent::{focusable_row, render_context_ring};
use crate::popover::PopoverDismissRegistry;
use crate::state::{MAX_CACHED_DELEGATION_PARENTS, WorkbenchState};
use crate::surface::{
    USAGE_CARD_W, render_quota_ring, render_usage_card, toggle_usage_card, usage_card_id,
};
use crate::theme::{DarkThemePreset, SagePalette};
use crate::ui::{Labeled as _, follow_keyboard};

pub(crate) const OVERVIEW_HEADING_H: f32 = 34.0;
pub(crate) const OVERVIEW_MIN_H: f32 = 192.0;
const USAGE_AGE_CHECK: Duration = Duration::from_secs(60);

#[derive(PartialEq)]
struct Shown {
    look: (UiTheme, DarkThemePreset),
    computer: SharedString,
    chat_id: Option<String>,
    model: Option<OverviewModel>,
}

impl Shown {
    fn new(state: &WorkbenchState) -> Self {
        Self {
            look: (state.theme, state.dark_preset),
            computer: state.local_device_name().to_owned().into(),
            chat_id: state.active_chat_id.clone(),
            model: state
                .overview_visible()
                .then(|| OverviewModel::collect(state)),
        }
    }
}

pub(crate) struct OverviewPanel {
    state: Entity<WorkbenchState>,
    shown: Shown,
    open_usage: Option<HarnessBrand>,
    thread_chats: Vec<String>,
    focus: FocusHandle,
    card_focus: FocusHandle,
    focus_before_card: Option<FocusHandle>,
    scroll: ScrollHandle,
    _usage_age: Task<()>,
    _subscription: Subscription,
}

impl OverviewPanel {
    pub(crate) fn new(state: Entity<WorkbenchState>, cx: &mut Context<Self>) -> Self {
        Self {
            shown: Shown::new(state.read(cx)),
            open_usage: None,
            thread_chats: Vec::new(),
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
        let thread = (state.active_chat_id.as_deref())
            .filter(|_| state.overview_visible())
            .and_then(|chat_id| state.thread_of_chat(chat_id));
        let Some(thread) = thread.filter(|thread| thread.chat_ids != self.thread_chats) else {
            return;
        };
        let project_id = thread.thread.project_id.clone();
        self.thread_chats.clone_from(&thread.chat_ids);
        self.state.update(cx, |state, cx| {
            for chat_id in (self.thread_chats.iter()).take(MAX_CACHED_DELEGATION_PARENTS / 2) {
                state.ensure_delegated_subthreads_loaded(&project_id, chat_id, cx);
            }
        });
    }

    pub(crate) fn give_up_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.contains_focused(window, cx) {
            window.blur(cx);
        }
    }

    fn render_heading(&self, palette: SagePalette, cx: &Context<Self>) -> impl IntoElement + use<> {
        let open = self.shown.model.is_some();
        let chevron = if open {
            AssetIcon::ChevronDown
        } else {
            AssetIcon::ChevronRight
        };
        focusable_row("overview-heading", &palette)
            .debug_selector(|| "overview-heading".into())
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
            .child(
                Icon::new(chevron)
                    .size(px(12.0))
                    .flex_shrink_0()
                    .text_color(palette.text_muted),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_muted)
                    .child("Overview"),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .px(px(6.0))
                    .h(px(20.0))
                    .gap(px(4.0))
                    .rounded(px(5.0))
                    .bg(palette.row_hover)
                    .text_color(palette.text_muted)
                    .child(
                        Icon::new(AssetIcon::Laptop)
                            .size(px(11.0))
                            .flex_shrink_0()
                            .text_color(palette.text_dim),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(10.5))
                            .child(self.shown.computer.clone()),
                    ),
            )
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
                        .text_size(px(11.0))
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
            .when_some(model.goal.as_ref(), |el, goal| {
                el.child(render_goal_section(state, goal, palette))
            })
            .when(!model.plan_steps.is_empty(), |el| {
                el.child(render_tasks_stepper(
                    state,
                    &model.plan_steps,
                    model.plan_turn_ended,
                    model.plan_proceed.as_ref(),
                    palette,
                ))
            })
            .child(render_surfaces(
                state,
                model.changed_count,
                model.command_count,
                model.total_add,
                model.total_del,
                palette,
                cx,
            ))
            .when(!model.subagents.is_empty(), |el| {
                el.child(render_subagents_section(
                    state,
                    self.shown.chat_id.as_deref(),
                    &model.subagents,
                    &self.shown.computer,
                    palette,
                ))
            })
            .when(!model.bg_tasks.is_empty(), |el| {
                el.child(render_bg_tasks_section(state, &model.bg_tasks, palette))
            })
            .when(!model.artifact_rows.is_empty(), |el| {
                el.child(render_artifacts_section(
                    state,
                    &model.artifact_rows,
                    model.artifact_count,
                    palette,
                ))
            })
            .when(!model.referenced_threads.is_empty(), |el| {
                el.child(render_referenced_threads_section(
                    state,
                    &model.referenced_threads,
                    palette,
                ))
            })
            .child(render_git_section(state, &model.git, palette));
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
