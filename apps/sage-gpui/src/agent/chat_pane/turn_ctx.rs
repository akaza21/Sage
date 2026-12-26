use std::sync::Arc;

use gpui::{Div, Entity, Hsla, Image, ParentElement as _, Styled as _, div};
use sage_acp_store::ItemProjection;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_workbench_store::TranscriptDisplayPrefs;

use super::ChatPane;
use super::annotations::ScopedAnnotationMarks;
use super::find_cache::FindMatch;
use super::image_cache::CollectedImage;
use super::shimmer::render_shimmer_text;
use super::turn_actions::TurnMessageActions;
use crate::mermaid::viewers::html_thumb_cache::HtmlThumbCache;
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
    pub turn_actions: TurnMessageActions,
    pub viewed_images: &'a [CollectedImage],
    pub resolved_images: &'a [Option<Arc<Image>>],
    pub resolved_attachments: &'a [Option<Arc<Image>>],
    pub resolved_attachment_names: &'a [Option<String>],
    pub turn_items: &'a [ItemProjection],
    pub html_thumbs: Option<&'a HtmlThumbCache>,
    pub narrow_pane: bool,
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
