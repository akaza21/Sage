use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Div, ElementId, Hsla, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, percentage, px,
};
use gpui_component::{Icon, StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_ui_model::{ChatRailStatusViewModel, RailSessionStatus, SubagentUiState};

use super::tinted_icon;
use crate::theme::{SagePalette, ui_px};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    NeedsInput,
    Review,
    Running,
    Interrupted,
    Waiting,
    Done,
    Failed,
}

impl Status {
    pub fn of_chat(rail: Option<ChatRailStatusViewModel>, done: bool) -> Self {
        match rail.map(|rail| rail.status) {
            Some(RailSessionStatus::Waiting) => Self::NeedsInput,
            Some(RailSessionStatus::Working) => Self::Running,
            _ if done => Self::Done,
            Some(RailSessionStatus::Failed) => Self::Failed,
            Some(RailSessionStatus::Interrupted) => Self::Interrupted,
            Some(RailSessionStatus::Idle | RailSessionStatus::Complete) | None => Self::Review,
        }
    }

    pub const fn of_subagent(state: SubagentUiState) -> Self {
        match state {
            SubagentUiState::WaitingApproval
            | SubagentUiState::WaitingInput
            | SubagentUiState::WaitingSpawnApproval => Self::NeedsInput,
            SubagentUiState::Starting | SubagentUiState::Running => Self::Running,
            SubagentUiState::Queued => Self::Waiting,
            SubagentUiState::Completed => Self::Done,
            SubagentUiState::Failed | SubagentUiState::TimedOut | SubagentUiState::Orphaned => {
                Self::Failed
            }
            SubagentUiState::Cancelled
            | SubagentUiState::Interrupted
            | SubagentUiState::NotStarted
            | SubagentUiState::Unknown => Self::Interrupted,
        }
    }

    const fn look(self, palette: &SagePalette) -> (&'static str, AssetIcon, Hsla) {
        match self {
            Self::NeedsInput => (
                "Needs input",
                AssetIcon::CircleQuestionMark,
                palette.warning,
            ),
            Self::Review => ("Review", AssetIcon::GitPullRequest, palette.accent_text),
            Self::Running => ("Running", AssetIcon::LoaderCircle, palette.accent),
            Self::Interrupted => ("Interrupted", AssetIcon::CirclePause, palette.text_muted),
            Self::Waiting => ("Waiting", AssetIcon::Clock3, palette.text_muted),
            Self::Done => ("Done", AssetIcon::CircleCheck, palette.success),
            Self::Failed => ("Failed", AssetIcon::CircleAlert, palette.danger),
        }
    }

    pub fn icon(self, palette: &SagePalette) -> Icon {
        let (_, icon, color) = self.look(palette);
        tinted_icon(icon, 14.0, color).flex_shrink_0()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeTone {
    Info,
    Warning,
    Failure,
}

impl NoticeTone {
    pub const fn color(self, palette: &SagePalette) -> Hsla {
        match self {
            Self::Info => palette.accent,
            Self::Warning => palette.warning,
            Self::Failure => palette.danger,
        }
    }

    pub fn icon(self, size: f32, palette: &SagePalette) -> Icon {
        let icon = match self {
            Self::Info => AssetIcon::Info,
            Self::Warning => AssetIcon::TriangleAlert,
            Self::Failure => AssetIcon::CircleAlert,
        };
        tinted_icon(icon, size, self.color(palette)).flex_shrink_0()
    }
}

pub fn status_mark(id: impl Into<ElementId>, status: Status, palette: &SagePalette) -> AnyElement {
    let icon = status.icon(palette);
    if status != Status::Running {
        return icon.into_any_element();
    }
    let turn = Animation::new(Duration::from_secs(1))
        .repeat()
        .with_max_fps(20.0);
    icon.with_animation(id, turn, |icon, turn| icon.rotate(percentage(turn)))
        .into_any_element()
}

pub fn subagent_status_text(state: SubagentUiState) -> &'static str {
    match state {
        SubagentUiState::Completed => "Done",
        SubagentUiState::Queued => "Waiting",
        state if state.is_waiting() => "Needs input",
        state => state.label(),
    }
}

pub fn subagent_status_label(
    id: impl Into<ElementId>,
    state: SubagentUiState,
    palette: &SagePalette,
) -> Div {
    let text = subagent_status_text(state);
    labelled_status(id, Status::of_subagent(state), text, palette)
}

pub fn unread_dot(chat_id: &str, unread: bool, palette: &SagePalette) -> Option<Stateful<Div>> {
    unread.then(|| {
        let id = SharedString::from(format!("thread-unread-{chat_id}"));
        div()
            .id(id.clone())
            .debug_selector(move || id.to_string())
            .role(Role::Image)
            .aria_label("Unread")
            .size(px(6.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(palette.accent)
    })
}

pub fn status_label(id: impl Into<ElementId>, status: Status, palette: &SagePalette) -> Div {
    labelled_status(id, status, status.look(palette).0, palette)
}

fn labelled_status(
    id: impl Into<ElementId>,
    status: Status,
    label: &'static str,
    palette: &SagePalette,
) -> Div {
    let (_, _, color) = status.look(palette);
    let asks = matches!(status, Status::NeedsInput | Status::Review | Status::Failed);
    h_flex()
        .flex_shrink_0()
        .gap(px(6.0))
        .items_center()
        .whitespace_nowrap()
        .text_size(ui_px(12.0))
        .font_medium()
        .text_color(if asks { color } else { palette.text_secondary })
        .child(status_mark(id, status, palette))
        .child(label)
}
