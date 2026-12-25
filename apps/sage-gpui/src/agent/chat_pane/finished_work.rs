use std::collections::HashSet;

use gpui::{
    AnyElement, App, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Icon, StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_protocol::intent::session_event::{SessionNotice, SessionNoticeLevel};
use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::FileChangeProjection;
use sage_domain::resource::ResourceRef;
use sage_ui_model::transcript_subagents;

use super::format::collect_turn_file_changes;
use super::items::subcard_box;
use crate::agent::widgets::conversation_column;
use crate::requests::choice_surface;
use crate::state::{LoadedChat, RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, Status, status_label};

#[derive(Clone)]
pub(super) struct TurnReview {
    pub chat_id: Option<String>,
    pub turn_id: String,
    pub first_file: Option<ResourceRef>,
}

impl TurnReview {
    pub(super) fn new(
        chat_id: Option<&str>,
        turn_id: &str,
        changes: &[FileChangeProjection],
    ) -> Self {
        let first_file = changes.iter().find_map(|change| match &change.resource {
            SafeResourceLocation::Resource { resource } => Some(ResourceRef {
                root_id: resource.root_id.as_str().to_owned(),
                relative_path: resource.relative_path.as_str().to_owned(),
            }),
            SafeResourceLocation::Unavailable { .. } => None,
        });
        Self {
            chat_id: chat_id.map(str::to_owned),
            turn_id: turn_id.to_owned(),
            first_file,
        }
    }

    pub(super) fn open(&self, state: &Entity<WorkbenchState>, cx: &mut App) {
        let Self {
            chat_id,
            turn_id,
            first_file,
        } = self.clone();
        state.update(cx, |s, cx| {
            if let Some(file) = first_file {
                s.enter_editor_review_for_file_in_chat(chat_id, Some(turn_id), file, cx);
                return;
            }
            if let Some(chat_id) = chat_id
                && s.active_chat_id.as_ref() != Some(&chat_id)
            {
                if s.visible_chat_ids().contains(&chat_id) {
                    s.focus_visible_chat(chat_id, cx);
                } else {
                    s.select_chat(chat_id, cx);
                }
            }
            s.open_right_pane_lens(RightPaneLens::Changes, cx);
        });
    }
}

pub(super) fn centered_turn_slot(child: impl IntoElement) -> Div {
    conversation_column().flex_shrink_0().child(child)
}

pub(super) fn render_finished_work(
    s: &WorkbenchState,
    state: &Entity<WorkbenchState>,
    chat: &LoadedChat,
    slot_tag: &'static str,
    palette: &SagePalette,
) -> Option<Div> {
    let chat_id = chat.page.chat_id.as_str();
    let latest = chat.page.turns.as_slice().first()?;
    if s.is_transient_delegated_child(chat_id) {
        return None;
    }
    let row = s.thread_of_chat(chat_id);
    let thread_id = row.map_or(chat_id, |row| row.thread.thread_id.as_str());
    if s.done_chat_ids.contains(thread_id) {
        return (thread_id == chat_id).then(|| render_done(chat_id, slot_tag, state, palette));
    }
    if latest.state != TurnState::Completed || s.chat_status(chat_id) != Some(Status::Review) {
        return None;
    }
    let subagents = transcript_subagents([latest.items.as_slice()], HashSet::new());
    if subagents.iter().any(|subagent| subagent.state.is_active()) {
        return None;
    }
    let (changes, _) = collect_turn_file_changes(latest.items.as_slice());
    (!changes.is_empty()).then(|| {
        let review = TurnReview::new(Some(chat_id), latest.id.as_str(), &changes);
        render_review(review, slot_tag, state, palette)
    })
}

fn render_review(
    review: TurnReview,
    slot_tag: &'static str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Div {
    let label = if review.first_file.is_some() {
        "Review in Editor"
    } else {
        "Review changes"
    };
    let state = state.clone();
    let id = format!("review-work-{slot_tag}");
    subcard_box(palette)
        .items_start()
        .p(px(14.0))
        .gap(px(10.0))
        .child(status_label(
            SharedString::from(format!("review-status-{slot_tag}")),
            Status::Review,
            palette,
        ))
        .child(
            div()
                .text_size(px(15.0))
                .line_height(px(22.0))
                .font_semibold()
                .text_color(palette.text_primary)
                .child("The change is ready for code review."),
        )
        .child(
            work_button(id, label, true, palette)
                .child(Icon::new(AssetIcon::ArrowUpRight).size(px(13.0)))
                .on_click(move |click, _, cx| {
                    if click.click_count() < 2 {
                        review.open(&state, cx);
                    }
                }),
        )
}

fn render_done(
    chat_id: &str,
    slot_tag: &'static str,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Div {
    let (reopen, reopened) = (state.clone(), chat_id.to_owned());
    let (carry, carried) = (state.clone(), chat_id.to_owned());
    let (link, focus) = (palette.accent_text, palette.accent);
    let id = format!("continue-work-{slot_tag}");
    let selector = id.clone();
    h_flex()
        .gap(px(9.0))
        .child(
            work_button(format!("reopen-work-{slot_tag}"), "Reopen", false, palette).on_click(
                move |_, _, cx| reopen.update(cx, |s, cx| s.set_done(&reopened, false, cx)),
            ),
        )
        .child(
            h_flex()
                .id(SharedString::from(id))
                .debug_selector(move || selector.clone())
                .h(px(32.0))
                .px(px(6.0))
                .gap(px(6.0))
                .rounded(px(7.0))
                .border_1()
                .border_color(gpui::transparent_black())
                .text_size(px(13.0))
                .font_medium()
                .text_color(link)
                .cursor_pointer()
                .hover(move |button| button.bg(link.opacity(0.12)))
                .tab_index(0)
                .show_when_reached()
                .focus_visible(move |button| button.border_color(focus))
                .role(Role::Button)
                .aria_label("Continue in Surface")
                .child("Continue in Surface")
                .child(Icon::new(AssetIcon::ArrowUpRight).size(px(13.0)))
                .on_click(move |_, _, cx| {
                    carry.update(cx, |s, cx| s.continue_in_surface(&carried, cx));
                }),
        )
}

fn work_button(
    id: String,
    label: &'static str,
    primary: bool,
    palette: &SagePalette,
) -> Stateful<Div> {
    let selector = id.clone();
    choice_surface(h_flex().id(SharedString::from(id)), label, primary, palette)
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .h(px(32.0))
        .px(px(12.0))
        .gap(px(7.0))
        .rounded(px(7.0))
        .text_size(px(13.0))
        .child(label)
}

pub(super) fn render_session_notices(
    chat: &LoadedChat,
    chat_key: &str,
    state: &WorkbenchState,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let now_seconds = sage_core::time::now_millis() / 1_000;
    let is_shown = |notice: &&SessionNotice| {
        let text = notice.text.as_str();
        !notice.diagnostic
            && (notice.usage_limit.as_ref()).is_none_or(|limit| {
                notice.level != SessionNoticeLevel::Info
                    && limit.resets_at.is_none_or(|at| at > now_seconds)
            })
            && (!text.starts_with(sage_acp_core::CODEX_REFUSES_EDITS_START)
                || state.codex_refuses_edits_in(chat_key))
            && text
                .strip_suffix(crate::runtime::new_session::FORGETS_EARLIER_MESSAGES)
                .is_none_or(|name| {
                    (state.harness_for_chat(chat_key)).is_none_or(|harness| harness.name == name)
                })
    };
    let notices = chat.page.session_notices.iter().filter(is_shown);
    let notices: Vec<_> = notices.collect();
    if notices.is_empty() {
        return None;
    }
    let mut strip = conversation_column()
        .flex()
        .flex_col()
        .debug_selector(|| "session-notices-strip".into())
        .pb(px(4.0))
        .gap(px(4.0));
    for notice in notices.iter().rev().take(3) {
        let tone = match notice.level {
            SessionNoticeLevel::Error => palette.danger,
            SessionNoticeLevel::Warning => palette.warning,
            SessionNoticeLevel::Info => palette.text_muted,
        };
        strip = strip.child(
            h_flex()
                .px(px(10.0))
                .py(px(5.0))
                .gap(px(7.0))
                .items_center()
                .rounded(px(8.0))
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline)
                .child(div().size(px(6.0)).rounded_full().bg(tone).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(11.5))
                        .text_color(palette.text_secondary)
                        .child(notice.text.as_str().to_owned()),
                ),
        );
    }
    Some(strip.into_any_element())
}
