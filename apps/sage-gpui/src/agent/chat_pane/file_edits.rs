//! Bounded (32-file) `42px` Changed-Files Summary card with `Review` CTA & peek rows.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use sage_acp_protocol::intent::SafeResourceLocation;
use sage_acp_store::{FileChangeProjection, FileOperation};
use sage_domain::resource::ResourceRef;

use super::ChatPane;
use super::items::subcard_box;
use crate::state::{RightPaneLens, WorkbenchState};
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

const MAX_CHANGED_FILES: usize = 32;

pub(super) struct FileEditsProps<'a> {
    pub changes: &'a [FileChangeProjection],
    pub truncated: bool,
    pub expanded: bool,
    pub slot_tag: &'a str,
    pub item_id: &'a str,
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
    } = *props;
    let bounded: Vec<&FileChangeProjection> = changes.iter().take(MAX_CHANGED_FILES).collect();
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
                        review_st.update(cx, |s, cx| {
                            s.right_pane_lens = RightPaneLens::Changes;
                            s.set_right_pane(true, s.right_pane_expanded, cx);
                            cx.notify();
                        });
                    })
                    .child("Review"),
            ),
    );

    if expanded {
        for (idx, ch) in bounded.into_iter().enumerate() {
            card = card.child(render_file_edit_row(
                ch,
                format!("fedit-{slot_tag}-{item_id}-{idx}"),
                format!("fpeek-{slot_tag}-{item_id}-{idx}"),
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

fn render_file_edit_row(
    ch: &FileChangeProjection,
    row_id: String,
    peek_id: String,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> impl IntoElement {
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
    let review_st = state.clone();
    let review_res = clickable.clone();
    let peek_st = state.clone();
    let hover_bg = palette.row_hover;

    h_flex()
        .id(SharedString::from(row_id))
        .h(px(30.0))
        .px(px(12.0))
        .gap(px(8.0))
        .items_center()
        .when(review_res.is_some(), |d| {
            d.cursor_pointer().hover(move |s| s.bg(hover_bg))
        })
        .on_click(move |_, _, cx| {
            if let Some(res) = review_res.clone() {
                review_st.update(cx, |s, cx| s.enter_editor_review_for_file(res, cx));
            }
        })
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::BOLD)
                .text_color(op_color)
                .child(op_tag),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .child(path_text),
        )
        .when_some(ch.additions, |d, a| {
            d.child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.success)
                    .child(format!("+{a}")),
            )
        })
        .when_some(ch.deletions, |d, del| {
            d.child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.danger)
                    .child(format!("−{del}")),
            )
        })
        .when_some(clickable, |d, res| {
            d.child(
                Button::new(SharedString::from(peek_id))
                    .icon(IconName::Eye)
                    .ghost()
                    .xsmall()
                    .compact()
                    .tooltip("Peek file in right pane")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        peek_st.update(cx, |s, cx| {
                            s.peek_file_in_right_pane(res.clone(), cx);
                        });
                    }),
            )
        })
}
