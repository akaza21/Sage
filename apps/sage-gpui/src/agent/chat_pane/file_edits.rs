//! Bounded (32-file) `42px` Changed-Files Summary card with `Review` CTA & file-edit rows.

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex};
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_store::{FileChangeProjection, FileOperation};
use sage_domain::resource::ResourceRef;

use super::ChatPane;
use super::items::subcard_box;
use crate::file_icons::render_file_icon;
use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const MAX_CHANGED_FILES: usize = 32;

pub(super) struct FileEditsProps<'a> {
    pub changes: &'a [FileChangeProjection],
    pub truncated: bool,
    pub expanded: bool,
    pub slot_tag: &'a str,
    pub item_id: &'a str,
    pub chat_id: Option<&'a str>,
    pub turn_id: &'a str,
}

/// Renders the bounded (32-file) `42px` Changed-Files Summary card with `Review` CTA.
pub(super) fn render_file_edits_card(
    props: &FileEditsProps<'_>,
    pane: &Entity<ChatPane>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let FileEditsProps {
        changes,
        truncated,
        expanded,
        slot_tag,
        item_id,
        chat_id,
        turn_id,
    } = *props;
    let bounded: Vec<&FileChangeProjection> = changes.iter().take(MAX_CHANGED_FILES).collect();
    let first_resource = bounded.iter().find_map(|ch| match &ch.resource {
        SafeResourceLocation::Resource { resource } => Some(ResourceRef {
            root_id: resource.root_id.as_str().to_owned(),
            relative_path: resource.relative_path.as_str().to_owned(),
        }),
        SafeResourceLocation::Unavailable { .. } => None,
    });
    let count = bounded.len();
    let total_add: u32 = bounded.iter().filter_map(|c| c.additions).sum();
    let total_del: u32 = bounded.iter().filter_map(|c| c.deletions).sum();
    let count_label = if count == 1 {
        "1 file changed".to_owned()
    } else {
        format!("{count} files changed")
    };
    let toggle_pane = pane.clone();
    let toggle_key = format!("{slot_tag}-diff-{item_id}");
    let review_st = state.clone();
    let review_chat_id = chat_id.map(str::to_owned);
    let review_turn_id = turn_id.to_owned();
    let hover = palette.row_hover;

    let mut card = subcard_box(palette).child(
        h_flex()
            .id(SharedString::from(format!("diff-hdr-{slot_tag}-{item_id}")))
            .h(px(42.0))
            .px(px(12.0))
            .gap(px(8.0))
            .items_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .when(expanded, |d| d.border_b_1().border_color(palette.hairline))
            .on_click(move |_, _, cx| {
                toggle_pane.update(cx, |this, cx| {
                    if !this.expanded_diffs.remove(&toggle_key) {
                        this.expanded_diffs.insert(toggle_key.clone());
                    }
                    cx.notify();
                });
            })
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(12.0))
                .text_color(palette.text_muted),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text_primary)
                    .child(count_label),
            )
            .when(total_add > 0 || total_del > 0, |d| {
                d.child(
                    h_flex()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .child(
                            div()
                                .text_color(palette.success)
                                .child(format!("+{total_add}")),
                        )
                        .child(
                            div()
                                .text_color(palette.danger)
                                .child(format!("−{total_del}")),
                        ),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .id(SharedString::from(format!("diff-rev-{slot_tag}-{item_id}")))
                    .h(px(26.0))
                    .px(px(10.0))
                    .rounded(px(7.0))
                    .bg(palette.fill_soft)
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text_primary)
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let (cid, tid, res) = (
                            review_chat_id.clone(),
                            review_turn_id.clone(),
                            first_resource.clone(),
                        );
                        review_st.update(cx, |s, cx| {
                            if let Some(res) = res {
                                s.enter_editor_review_for_file_in_chat(cid, Some(tid), res, cx);
                            } else {
                                if let Some(cid) = cid
                                    && s.active_chat_id.as_deref() != Some(cid.as_str())
                                {
                                    if s.visible_chat_ids().iter().any(|id| id == &cid) {
                                        s.focus_visible_chat(cid, cx);
                                    } else {
                                        s.select_chat(cid, cx);
                                    }
                                }
                                s.open_right_pane_lens(RightPaneLens::Changes, cx);
                            }
                        });
                    })
                    .child("Review"),
            ),
    );

    if expanded {
        for (idx, ch) in bounded.into_iter().enumerate() {
            card = card.child(render_file_edit_row(
                ch,
                chat_id,
                turn_id,
                format!("fedit-{slot_tag}-{item_id}-{idx}"),
                format!("fedit-open-{slot_tag}-{item_id}-{idx}"),
                state,
                palette,
            ));
        }
        if truncated || changes.len() > MAX_CHANGED_FILES {
            card = card.child(
                div()
                    .px(px(12.0))
                    .py(px(6.0))
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child("Additional edits truncated (32 file limit)."),
            );
        }
    }
    card.into_any_element()
}

#[derive(IntoElement)]
struct FileEditRow {
    path_text: String,
    clickable: Option<ResourceRef>,
    op_tag: &'static str,
    op_color: gpui::Hsla,
    additions: Option<u32>,
    deletions: Option<u32>,
    chat_id: Option<String>,
    turn_id: String,
    row_id: String,
    open_editor_id: String,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for FileEditRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let root_badge = self.clickable.as_ref().and_then(|res| {
            let st = self.state.read(cx);
            st.has_multiple_roots()
                .then(|| st.root_display_name(&res.root_id).map(str::to_owned))
                .flatten()
        });
        let review_st = self.state.clone();
        let review_res = self.clickable.clone();
        let row_chat_id = self.chat_id.clone();
        let row_turn_id = self.turn_id.clone();
        let hover_bg = self.palette.row_hover;

        h_flex()
            .id(SharedString::from(self.row_id))
            .h(px(30.0))
            .px(px(12.0))
            .gap(px(8.0))
            .items_center()
            .when(review_res.is_some(), |d| {
                d.cursor_pointer().hover(move |s| s.bg(hover_bg))
            })
            .on_click(move |_, _, cx| {
                if let Some(res) = review_res.clone() {
                    let (cid, tid) = (row_chat_id.clone(), row_turn_id.clone());
                    review_st.update(cx, |s, cx| {
                        s.open_diff_in_right_pane_for_chat(cid, Some(tid), res, cx);
                    });
                }
            })
            .child(render_file_icon(&self.path_text, 13.0, &self.palette))
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(self.op_color)
                    .child(self.op_tag),
            )
            .when_some(root_badge, |d, rn| {
                d.child(
                    div()
                        .px(px(4.0))
                        .py(px(1.0))
                        .flex_shrink_0()
                        .rounded(px(4.0))
                        .bg(self.palette.fill_soft)
                        .text_size(px(10.0))
                        .text_color(self.palette.text_muted)
                        .child(rn),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(px(12.0))
                    .text_color(self.palette.text_secondary)
                    .child(self.path_text),
            )
            .when_some(self.additions, |d, a| {
                d.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(self.palette.success)
                        .child(format!("+{a}")),
                )
            })
            .when_some(self.deletions, |d, del| {
                d.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(self.palette.danger)
                        .child(format!("−{del}")),
                )
            })
            .when_some(self.clickable, |d, res| {
                d.child(
                    crate::agent::widgets::open_review_in_editor_button_for_turn(
                        self.open_editor_id,
                        res,
                        self.chat_id,
                        self.turn_id,
                        self.state,
                    ),
                )
            })
    }
}

fn render_file_edit_row(
    ch: &FileChangeProjection,
    chat_id: Option<&str>,
    turn_id: &str,
    row_id: String,
    open_editor_id: String,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> FileEditRow {
    let (path_text, clickable) = match &ch.resource {
        SafeResourceLocation::Resource { resource } => (
            resource.relative_path.as_str().to_owned(),
            Some(ResourceRef {
                root_id: resource.root_id.as_str().to_owned(),
                relative_path: resource.relative_path.as_str().to_owned(),
            }),
        ),
        SafeResourceLocation::Unavailable { label, .. } => (label.as_str().to_owned(), None),
    };
    let (op_tag, op_color) = match ch.operation {
        FileOperation::Created => ("A", palette.success),
        FileOperation::Updated => ("M", palette.accent),
        FileOperation::Deleted => ("D", palette.danger),
    };
    FileEditRow {
        path_text,
        clickable,
        op_tag,
        op_color,
        additions: ch.additions,
        deletions: ch.deletions,
        chat_id: chat_id.map(str::to_owned),
        turn_id: turn_id.to_owned(),
        row_id,
        open_editor_id,
        state: state.clone(),
        palette: *palette,
    }
}
