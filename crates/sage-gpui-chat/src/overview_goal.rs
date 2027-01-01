//! Pinned `Goal` section at the top of `Overview` (above `Tasks`): driven by native
//! `page.goal` (`GoalState::Goal`) with fallback to active `/goal <objective>` prompts.

use gpui::{
    Entity, FontWeight, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, px,
};
use gpui_component::h_flex;
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_core::{GoalState, GoalStatus};
use sage_acp_store::{ItemContent, TextRole};
use sage_host_protocol::rpc::WireGoalChange;

use super::overview_parts::{count_pill, marked_title, section, small_button};
use sage_gpui_core::state::{LoadedChat, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{picks, words};

const MAX_OBJECTIVE_CHARS: usize = 180;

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
pub(super) fn extract_overview_goal(chat: &LoadedChat) -> Option<OverviewGoalView> {
    let GoalState::Goal { snapshot } = &chat.page.goal else {
        return goal_of_prompts(chat);
    };
    let can = (chat.page.current_session()).map(|session| &session.capabilities.goal);
    let status_label = match snapshot.status {
        GoalStatus::Active => "Active",
        GoalStatus::Paused => "Paused",
        GoalStatus::Blocked => "Blocked",
        GoalStatus::UsageLimited => "Usage limit",
        GoalStatus::BudgetLimited => "Budget limit",
        GoalStatus::Complete => "Complete",
    };
    let status_is_active = snapshot.status == GoalStatus::Active;
    let rounds = snapshot.progress.as_ref().map_or(0, |done| done.iterations);
    let rounds = (rounds > 0).then(|| format!("{rounds} iter"));
    let time = match snapshot.time_used_seconds {
        0 => None,
        seconds @ 1..60 => Some(format!("{seconds}s")),
        seconds => Some(format!("{}m", seconds / 60)),
    };
    let parts: Vec<_> = rounds.into_iter().chain(time).collect();
    Some(OverviewGoalView {
        objective: snapshot.objective.clone(),
        status_label,
        status_is_active,
        status_is_done: snapshot.status == GoalStatus::Complete,
        meta: (!parts.is_empty()).then(|| parts.join(" · ")),
        can_pause: status_is_active && can.is_some_and(|can| can.pause),
        can_clear: can.is_some_and(|can| can.clear),
    })
}

fn goal_of_prompts(chat: &LoadedChat) -> Option<OverviewGoalView> {
    let turns = chat.page.turns.as_slice().iter();
    let mut asked = (turns.flat_map(|turn| turn.items.as_slice())).filter_map(|item| {
        let (ItemContent::UserPrompt { text }
        | ItemContent::Text {
            role: TextRole::User,
            text,
            ..
        }) = &item.content
        else {
            return None;
        };
        let rest = text.as_str().trim_start().strip_prefix("/goal")?;
        (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
    });
    let asked = asked.next()?;
    if asked.is_empty() || asked.eq_ignore_ascii_case("clear") {
        return None;
    }
    let running = chat.view.cancellable_turn_id.is_some();
    let objective = match asked.char_indices().nth(MAX_OBJECTIVE_CHARS) {
        Some((end, _)) => format!("{}…", &asked[..end]),
        None => asked.to_owned(),
    };
    Some(OverviewGoalView {
        objective,
        status_label: if running { "Active" } else { "Goal" },
        status_is_active: running,
        status_is_done: false,
        meta: None,
        can_pause: false,
        can_clear: false,
    })
}

/// Renders the pinned `Goal` section at the very top of Overview (above `Tasks`).
pub(super) fn render_goal_section(
    state: &Entity<WorkbenchState>,
    goal: &OverviewGoalView,
    palette: SagePalette,
) -> impl IntoElement + use<> {
    let action = |id, label, name: &'static str, action: WireGoalChange| {
        small_button(id, label, name, palette).on_click(picks(state, move |state, _, cx| {
            state.mutate_active_goal(action, cx);
        }))
    };
    let pause = (goal.can_pause).then(|| {
        action(
            "ov-goal-pause",
            "Pause",
            "Pause goal",
            WireGoalChange::Pause,
        )
    });
    let clear = (goal.can_clear).then(|| {
        action(
            "ov-goal-clear",
            "Clear",
            "Clear goal",
            WireGoalChange::Clear,
        )
    });
    let (badge_fg, badge_bg) = if goal.status_is_done {
        (palette.success, palette.row_hover)
    } else if goal.status_is_active {
        (palette.accent_text, palette.accent_surface)
    } else {
        (palette.text_muted, palette.row_hover)
    };
    let badge = count_pill(goal.status_label, palette)
        .border_0()
        .bg(badge_bg)
        .font_weight(FontWeight::MEDIUM)
        .text_color(badge_fg);
    let meta = goal.meta.clone();
    let heading = h_flex()
        .gap(px(6.0))
        .child(marked_title(AssetIcon::Sparkles, "Goal", palette))
        .child(badge)
        .children(meta.map(|meta| words(10.5, palette.text_dim, meta)))
        .child(div().flex_1())
        .children(pause)
        .children(clear);
    let objective = words(12.0, palette.text_primary, goal.objective.clone())
        .w_full()
        .whitespace_normal()
        .line_height(ui_px(17.5));
    section(palette)
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(5.0))
        .child(heading)
        .child(objective)
}
