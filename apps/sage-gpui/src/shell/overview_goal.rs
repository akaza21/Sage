//! Pinned `Goal` section at the top of `Overview` (above `Tasks`): driven by native
//! `page.goal` (`GoalState::Goal`) with fallback to active `/goal <objective>` prompts.

use gpui::{
    Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_core::{GoalAction, GoalState, GoalStatus};

use crate::state::{LoadedChat, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::KeyboardStop as _;

#[derive(PartialEq)]
pub(super) struct OverviewGoalView {
    pub objective: String,
    pub status_label: &'static str,
    pub status_is_active: bool,
    pub status_is_done: bool,
    pub meta: Option<String>,
    pub can_pause: bool,
    pub can_clear: bool,
}

/// Extracts active thread goal from native `page.goal` (Codex / Claude / Antigravity)
/// or falls back to the latest `/goal <objective>` directive in the chat so all harnesses
/// surface an unmistakable Goal section above `Tasks`.
pub(super) fn extract_overview_goal(chat: Option<&LoadedChat>) -> Option<OverviewGoalView> {
    let chat = chat?;
    let caps = chat
        .page
        .current_session_id
        .as_ref()
        .and_then(|sid| chat.page.sessions.as_slice().iter().find(|s| &s.id == sid))
        .map(|s| s.capabilities.goal);
    if let GoalState::Goal { snapshot } = &chat.page.goal {
        let (status_label, active, done) = match snapshot.status {
            GoalStatus::Active => ("Active", true, false),
            GoalStatus::Paused => ("Paused", false, false),
            GoalStatus::Blocked => ("Blocked", false, false),
            GoalStatus::UsageLimited => ("Usage limit", false, false),
            GoalStatus::BudgetLimited => ("Budget limit", false, false),
            GoalStatus::Complete => ("Complete", false, true),
        };
        let mut parts = Vec::new();
        if let Some(p) = &snapshot.progress
            && p.iterations > 0
        {
            parts.push(format!("{} iter", p.iterations));
        }
        if snapshot.time_used_seconds >= 60 {
            parts.push(format!("{}m", snapshot.time_used_seconds / 60));
        } else if snapshot.time_used_seconds > 0 {
            parts.push(format!("{}s", snapshot.time_used_seconds));
        }
        return Some(OverviewGoalView {
            objective: snapshot.objective.clone(),
            status_label,
            status_is_active: active,
            status_is_done: done,
            meta: (!parts.is_empty()).then(|| parts.join(" · ")),
            can_pause: active && caps.is_some_and(|c| c.pause),
            can_clear: caps.is_some_and(|c| c.clear),
        });
    }
    for turn in chat.page.turns.as_slice() {
        for item in turn.items.as_slice() {
            let text = match &item.content {
                sage_acp_store::ItemContent::UserPrompt { text } => text.as_str(),
                sage_acp_store::ItemContent::Text {
                    role: sage_acp_store::TextRole::User,
                    text,
                    ..
                } => text.as_str(),
                _ => continue,
            };
            let trimmed = text.trim_start();
            if let Some(rest) = trimmed
                .strip_prefix("/goal")
                .filter(|r| r.is_empty() || r.starts_with(char::is_whitespace))
            {
                let obj = rest.trim();
                if obj.is_empty() || obj.eq_ignore_ascii_case("clear") {
                    return None;
                }
                let running = chat.view.cancellable_turn_id.is_some();
                let mut objective: String = obj.chars().take(180).collect();
                if obj.chars().count() > 180 {
                    objective.push('…');
                }
                return Some(OverviewGoalView {
                    objective,
                    status_label: if running { "Active" } else { "Goal" },
                    status_is_active: running,
                    status_is_done: false,
                    meta: None,
                    can_pause: false,
                    can_clear: false,
                });
            }
        }
    }
    None
}

/// Renders the pinned `Goal` section at the very top of Overview (above `Tasks`).
pub(super) fn render_goal_section(
    state: &Entity<WorkbenchState>,
    goal: &OverviewGoalView,
    palette: SagePalette,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let (pause_st, clear_st) = (state.clone(), state.clone());
    let badge_fg = if goal.status_is_done {
        palette.success
    } else if goal.status_is_active {
        palette.accent_text
    } else {
        palette.text_muted
    };
    let badge_bg = if goal.status_is_active {
        palette.accent_surface
    } else {
        palette.row_hover
    };
    v_flex()
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(5.0))
        .border_b_1()
        .border_color(palette.hairline)
        .child(
            h_flex()
                .gap(px(6.0))
                .items_center()
                .child(
                    Icon::new(AssetIcon::Sparkles)
                        .size(px(13.0))
                        .text_color(palette.accent),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_muted)
                        .child("Goal"),
                )
                .child(
                    div()
                        .px(px(6.0))
                        .h(px(18.0))
                        .rounded(px(5.0))
                        .bg(badge_bg)
                        .flex()
                        .items_center()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(badge_fg)
                        .child(goal.status_label),
                )
                .when_some(goal.meta.as_ref(), |row, m| {
                    row.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(palette.text_dim)
                            .child(m.clone()),
                    )
                })
                .child(div().flex_1())
                .when(goal.can_pause, |row| {
                    row.child(
                        div()
                            .id("ov-goal-pause")
                            .button_stop("Pause goal", &palette)
                            .px(px(6.0))
                            .h(px(19.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .text_size(px(10.5))
                            .text_color(palette.text_muted)
                            .on_click(move |_, _, cx| {
                                pause_st.update(cx, |s, cx| {
                                    s.mutate_active_goal(GoalAction::PauseExisting, cx);
                                });
                            })
                            .child("Pause"),
                    )
                })
                .when(goal.can_clear, |row| {
                    row.child(
                        div()
                            .id("ov-goal-clear")
                            .button_stop("Clear goal", &palette)
                            .px(px(6.0))
                            .h(px(19.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .text_size(px(10.5))
                            .text_color(palette.text_muted)
                            .on_click(move |_, _, cx| {
                                clear_st.update(cx, |s, cx| {
                                    s.mutate_active_goal(GoalAction::ClearExisting, cx);
                                });
                            })
                            .child("Clear"),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .whitespace_normal()
                .text_size(px(12.0))
                .line_height(px(17.5))
                .text_color(palette.text_primary)
                .child(goal.objective.clone()),
        )
}
