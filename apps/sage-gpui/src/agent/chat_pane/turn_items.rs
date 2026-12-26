//! One item of a turn, and the text of an answer.

use std::sync::Arc;

use gpui::{
    AnyElement, Div, Entity, Hsla, Image, IntoElement, ParentElement as _, Styled as _, div,
};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::{ItemContent, ItemProjection};
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_ui_model::SubagentUiState;
use sage_workbench_store::TranscriptDisplayPrefs;

use super::super::{TurnErrorBannerProps, render_turn_error_banner};
use super::ChatPane;
use super::annotations::ScopedAnnotationMarks;
use super::approval_ui::render_resolved_permission_pill;
use super::artifact_card::ArtifactCardRenderCtx;
use super::cards::{opt_str, render_tool_item};
use super::error_format::format_turn_error_for_harness;
use super::find_cache::FindMatch;
use super::format::work_time;
use super::image_cache::CollectedImage;
use super::images_strip::images_sent_with;
use super::items::render_info_pill;
use super::md_view::FindHighlight;
use super::shimmer::render_shimmer_text;
use super::subagent_row::{SubagentRowProps, render_subagent_row};
use super::thought::render_thought;
use super::tool_extra::{render_compaction_notice, render_unsupported_pill};
use super::user_bubble::{UserBubbleProps, render_user_bubble};
use crate::mermaid::ChatMarkdown;
use crate::theme::SagePalette;

/// What every part of a turn needs to draw itself.
pub(super) struct TurnRenderCtx<'a> {
    pub pane_ref: &'a ChatPane,
    pub pane: &'a Entity<ChatPane>,
    pub palette: &'a SagePalette,
    pub chat_id: Option<&'a str>,
    pub harness_id: Option<&'a str>,
    pub harness_brand: Option<HarnessBrand>,
    pub harness_display_name: Option<&'a str>,
    pub author: Option<&'a HarnessDefinition>,
    pub chat_running: bool,
    pub is_latest_turn: bool,
    pub read_only: bool,
    pub access_is_read_only: bool,
    pub auth_recovered: bool,
    pub hide_user_bubble: bool,
    pub base_item_idx: usize,
    pub active_find: Option<FindMatch>,
    pub find_query: Option<&'a str>,
    pub shimmer_phase: f32,
    pub transcript_display: TranscriptDisplayPrefs,
    pub turn_actions: super::turn_actions::TurnMessageActions,
    pub viewed_images: &'a [CollectedImage],
    pub resolved_images: &'a [Option<Arc<Image>>],
    pub resolved_attachments: &'a [Option<Arc<Image>>],
    pub resolved_attachment_names: &'a [Option<String>],
    pub turn_items: &'a [ItemProjection],
    pub artifact_ctx: ArtifactCardRenderCtx<'a>,
    pub annotation_marks: Option<&'a ScopedAnnotationMarks>,
}

impl TurnRenderCtx<'_> {
    /// `text` in `color`, with light moving over it while `live`.
    pub(super) fn moving_text(&self, text: &str, live: bool, color: Hsla) -> Div {
        div().text_color(color).child(render_shimmer_text(
            text,
            live,
            self.shimmer_phase,
            color,
            self.palette,
        ))
    }
}

pub(super) fn render_working_item(
    item: &ItemProjection,
    live: bool,
    ctx: &TurnRenderCtx<'_>,
    hl: FindHighlight<'_>,
) -> AnyElement {
    let (pane_ref, pane, palette) = (ctx.pane_ref, ctx.pane, ctx.palette);
    let slot_tag = pane_ref.slot.tag();
    match &item.content {
        ItemContent::ThoughtSummary { .. } if ctx.transcript_display.hide_thinking_blocks => {
            div().into_any_element()
        }
        ItemContent::ThoughtSummary { summary, .. } => {
            render_thought(item, summary.as_str(), live, ctx)
        }
        ItemContent::ToolCall { .. } => render_tool_item(item, ctx),
        ItemContent::UserPrompt { text } => {
            if text.as_str().trim().is_empty() {
                return div().into_any_element();
            }
            let exp_key = format!("{slot_tag}-p-{}", item.id.as_str());
            render_user_bubble(
                &UserBubbleProps {
                    slot_tag,
                    item_id: item.id.as_str(),
                    turn_id: item.turn_id.as_str(),
                    session_id: item.session_id.as_str(),
                    text: text.as_str(),
                    created_at: item.created_at,
                    expanded: pane_ref.expanded_prompts.contains(&exp_key),
                    chat_id: ctx.chat_id,
                    can_retry: false,
                    actions: super::turn_actions::TurnMessageActions::default(),
                    rewind_menu_open: false,
                    has_unloaded_newer: false,
                    hl,
                    jump_anchor: pane_ref.jump_anchor_of(item.id.as_str()),
                    attached_images: &images_sent_with(
                        item,
                        ctx.turn_items,
                        ctx.resolved_attachments,
                        ctx.resolved_attachment_names,
                    ),
                },
                pane,
                pane_ref.state.clone(),
                palette,
            )
            .into_any_element()
        }
        ItemContent::CompactionNotice {} => render_compaction_notice(palette),
        ItemContent::Unsupported {
            category, summary, ..
        } => render_unsupported_pill(category.as_str(), summary.as_str(), palette),
        ItemContent::PermissionRequest { state, .. } => {
            if matches!(
                state,
                ServerRequestState::Received | ServerRequestState::Asked
            ) {
                div().into_any_element()
            } else {
                render_resolved_permission_pill(item, palette)
            }
        }
        ItemContent::Text { text, .. } => pane_ref.render_answer_text(
            "wmd",
            (item.id.as_str(), text.as_str()),
            hl,
            ctx.annotation_marks,
            palette.text_secondary,
            palette,
        ),
        ItemContent::Error { message, .. } => {
            let formatted = format_turn_error_for_harness(
                None,
                Some(message.as_str()),
                false,
                sage_core::time::now_millis(),
                ctx.harness_display_name,
            );
            let err_key = format!("{slot_tag}-err-{}", item.id.as_str());
            let details_expanded = pane_ref.expanded_turns.contains(&err_key);
            render_turn_error_banner(
                &TurnErrorBannerProps {
                    slot_tag,
                    turn_id: item.id.as_str(),
                    session_id: "",
                    formatted: &formatted,
                    details_expanded,
                    retry_prompt: None,
                    chat_id: ctx.chat_id,
                    can_retry: false,
                    auth_recovered: ctx.auth_recovered,
                },
                pane,
                &pane_ref.state,
                palette,
            )
        }
        ItemContent::ExtensionMessage { label, text, .. } => {
            render_info_pill(format!("{}: {}", label.as_str(), text.as_str()), palette)
        }
        ItemContent::Collaboration {
            label,
            summary,
            receiver_labels,
            agent_key,
            agent_keys,
            agent_states,
            model,
            reasoning_effort,
            ..
        } => {
            let role = receiver_labels.as_slice().first().unwrap_or(label);
            let agents = agent_states.as_slice();
            let child_id = agent_key.as_ref().or(agent_keys.as_slice().first());
            let child_id = child_id.map(|key| key.as_str());
            let own = agents
                .iter()
                .find(|(key, _)| Some(key.as_str()) == child_id);
            let state = own.or(agents.first()).map(|(_, state)| state.as_str());
            let ui_state =
                SubagentUiState::from_native(state, item.tool_state, Some(item.lifecycle));
            let identity = pane_ref.subagent_ctx.resolve_native(
                item.session_id.as_str(),
                ctx.harness_id,
                opt_str(model),
                opt_str(reasoning_effort),
            );
            let row = SubagentRowProps {
                id: format!("sub-col-{slot_tag}-{}", item.id.as_str()),
                parent_chat_id: ctx.chat_id.filter(|_| !ctx.read_only),
                summary: summary.as_str(),
                duration_tag: work_time(item.created_at, item.terminal_at, item.updated_at),
                ..SubagentRowProps::new(
                    ctx,
                    item.id.as_str(),
                    child_id,
                    role.as_str(),
                    identity,
                    ui_state,
                )
            };
            render_subagent_row(&row, ctx)
        }
        _ => div().into_any_element(),
    }
}

impl ChatPane {
    /// The text of an answer. `prefix` keeps the final answer and the work before it apart.
    pub(super) fn render_answer_text(
        &self,
        prefix: &str,
        (item_id, text): (&str, &str),
        find: FindHighlight<'_>,
        annotation_marks: Option<&ScopedAnnotationMarks>,
        color: Hsla,
        palette: &SagePalette,
    ) -> AnyElement {
        let jump = self.turn_window.jump_anchor.as_ref();
        let block = ChatMarkdown {
            id: format!("{prefix}-{}-{item_id}", self.slot.tag()),
            item_id,
            find,
            scope: self.scope(),
            scroll_handle: self.scroll_handle.clone(),
            jump_anchor: jump.map(|(item, slot)| (item.as_str(), slot.clone())),
            annotation_marks,
            color,
        };
        block.render(text, &self.state, palette)
    }
}
