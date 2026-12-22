//! Sleek rounded Citation Chips rendered at the top of the Composer card header, with responsive
//! inline limits (2 desktop / 1 narrow), `...` overflow pill, and bounded Citations popover.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::{ComposerPopover, ComposerView};
use crate::agent::chat_pane::annotations::truncate_quote_preview;
use crate::popover::popover_surface;
use crate::state::{CitationSource, ComposerCitationMeta, ComposerContextChip, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{Labeled as _, ghost_icon_button};

const MAX_INLINE_DESKTOP: usize = 2;
const MAX_INLINE_NARROW: usize = 1;

fn citation_tooltip(meta: &ComposerCitationMeta) -> SharedString {
    let preview = truncate_quote_preview(&meta.quote, 160);
    match (meta.source_label.as_deref(), meta.comment.as_deref()) {
        (Some(src), Some(comment)) => format!("{src}: \"{preview}\"\nComment: {comment}").into(),
        (Some(src), None) => format!("{src}: \"{preview}\"").into(),
        (None, Some(comment)) => format!("\"{preview}\"\nComment: {comment}").into(),
        (None, None) => format!("\"{preview}\"").into(),
    }
}

pub(super) struct CitationChipsRowProps<'a> {
    pub chips: &'a [ComposerContextChip],
    pub chat_key: &'a str,
    pub slot_tag: &'a str,
    pub narrow: bool,
    pub popover_open: bool,
}

/// Renders compact rounded citation chips at the top of the composer pill card.
pub(super) fn render_citation_chips_row(
    props: &CitationChipsRowProps<'_>,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
    p: &SagePalette,
) -> impl IntoElement {
    let (chips, chat_key, slot_tag, narrow, popover_open) = (
        props.chips,
        props.chat_key,
        props.slot_tag,
        props.narrow,
        props.popover_open,
    );
    let citation_chips: Vec<&ComposerContextChip> =
        chips.iter().filter(|c| c.citation.is_some()).collect();
    let max_inline = if narrow {
        MAX_INLINE_NARROW
    } else {
        MAX_INLINE_DESKTOP
    };
    let hidden_count = citation_chips.len().saturating_sub(max_inline);
    let has_hidden_detail = citation_chips.iter().any(|c| {
        c.citation.as_ref().is_some_and(|m| {
            m.comment.is_some() || m.source_label.is_some() || m.quote.chars().count() > 36
        })
    });
    let show_overflow = hidden_count > 0 || has_hidden_detail;
    let chip_bg = if p.is_dark {
        p.row_selected
    } else {
        p.fill_soft
    };
    let hover = p.row_hover;
    let label_max_w = if narrow { 150.0 } else { 220.0 };
    let show_inline_comment = !narrow && citation_chips.len() == 1;

    let mut row = h_flex()
        .id(SharedString::from(format!("comp-cite-row-{slot_tag}")))
        .debug_selector(|| "composer-citation-chips".into())
        .w_full()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .px(px(12.0))
        .pt(px(10.0));

    for chip in citation_chips.iter().take(max_inline) {
        let Some(meta) = chip.citation.as_ref() else {
            continue;
        };
        let has_comment = meta.comment.is_some();
        let quote_label = truncate_quote_preview(&meta.quote, 56);
        let tip = citation_tooltip(meta);
        let st_rm = state.clone();
        let comp_click = composer.clone();
        let key_rm = chat_key.to_owned();
        let cid_rm = chip.id.clone();
        let cid_click = chip.id.clone();
        let source = meta.source;
        let chip_dom_id = SharedString::from(format!("cite-chip-{slot_tag}-{}", chip.id));

        let comment_snippet = (show_inline_comment)
            .then_some(meta.comment.as_deref())
            .flatten()
            .map(|c| truncate_quote_preview(c, 28));

        let pill = h_flex()
            .id(chip_dom_id)
            .debug_selector(|| "composer-citation-chip".into())
            .h(px(28.0))
            .pl(px(9.0))
            .pr(px(4.0))
            .gap(px(6.0))
            .items_center()
            .rounded(px(9.0))
            .bg(chip_bg)
            .border_1()
            .border_color(p.hairline_strong)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .labeled(tip)
            .on_click(move |_, win, cx| {
                cx.stop_propagation();
                match source {
                    CitationSource::Transcript => {
                        comp_click.update(cx, |c, cx| c.edit_citation_chip(&cid_click, win, cx));
                    }
                    CitationSource::Artifact => {
                        comp_click.update(cx, |c, cx| {
                            c.toggle_popover(ComposerPopover::Citations, win, cx);
                        });
                    }
                }
            })
            .child(
                Icon::new(AssetIcon::MessageSquare)
                    .size(px(12.0))
                    .text_color(if has_comment {
                        p.accent_text
                    } else {
                        p.text_muted
                    }),
            )
            .child(
                div()
                    .max_w(px(label_max_w))
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_primary)
                    .child(quote_label),
            )
            .when(has_comment, |d| {
                d.child(
                    div()
                        .size(px(5.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(p.accent),
                )
            })
            .when_some(comment_snippet, |d, snippet| {
                d.child(
                    div()
                        .max_w(px(110.0))
                        .min_w_0()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(p.accent_text)
                        .child(format!("· {snippet}")),
                )
            })
            .child(
                ghost_icon_button(
                    format!("rm-cite-{slot_tag}-{}", chip.id),
                    IconName::Close,
                    "Remove citation",
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    st_rm.update(cx, |s, cx| s.remove_context_chip(&key_rm, &cid_rm, cx));
                }),
            );
        row = row.child(pill);
    }

    if show_overflow {
        let comp_more = composer.clone();
        let more_bg = if popover_open { p.row_hover } else { chip_bg };
        let more_btn = h_flex()
            .id(SharedString::from(format!("cite-more-{slot_tag}")))
            .debug_selector(|| "composer-citations-overflow".into())
            .h(px(28.0))
            .px(px(8.0))
            .gap(px(4.0))
            .items_center()
            .justify_center()
            .rounded(px(9.0))
            .bg(more_bg)
            .border_1()
            .border_color(p.hairline_strong)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .labeled("Show all citations")
            .on_click(move |_, win, cx| {
                cx.stop_propagation();
                comp_more.update(cx, |c, cx| {
                    c.toggle_popover(ComposerPopover::Citations, win, cx);
                });
            })
            .child(
                Icon::new(IconName::Ellipsis)
                    .size(px(13.0))
                    .text_color(p.text_secondary),
            )
            .when(hidden_count > 0, |d| {
                d.child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child(format!("+{hidden_count}")),
                )
            });
        row = row.child(more_btn);
    }
    row
}

/// Bounded composer-anchored popover listing every staged citation with edit, remove, and clear.
pub(super) fn render_citations_popover(
    chips: &[ComposerContextChip],
    chat_key: &str,
    slot_tag: &str,
    narrow: bool,
    p: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let citation_chips: Vec<&ComposerContextChip> =
        chips.iter().filter(|c| c.citation.is_some()).collect();
    let count = citation_chips.len();
    let (clear_st, clear_comp, clear_key) = (state.clone(), composer.clone(), chat_key.to_owned());
    let hover = p.row_hover;

    let mut list = v_flex()
        .id(SharedString::from(format!("cite-pop-list-{slot_tag}")))
        .w_full()
        .max_h(px(240.0))
        .overflow_y_scrollbar()
        .gap(px(6.0));

    for chip in citation_chips {
        let Some(meta) = chip.citation.as_ref() else {
            continue;
        };
        let (st_rm, comp_edit) = (state.clone(), composer.clone());
        let (key_rm, cid_rm, cid_edit) = (chat_key.to_owned(), chip.id.clone(), chip.id.clone());
        let quote = truncate_quote_preview(&meta.quote, 180);
        let source_lbl = meta.source_label.clone();
        let comment = meta.comment.clone();

        let card = v_flex()
            .w_full()
            .p(px(8.0))
            .gap(px(4.0))
            .rounded(px(8.0))
            .bg(p.subcard)
            .border_1()
            .border_color(p.hairline)
            .child(
                h_flex()
                    .w_full()
                    .items_start()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.0))
                            .when_some(source_lbl, |col, src| {
                                col.child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_muted)
                                        .truncate()
                                        .child(src),
                                )
                            })
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .whitespace_normal()
                                    .text_size(px(12.0))
                                    .line_height(px(16.5))
                                    .text_color(p.text_primary)
                                    .child(format!("“{quote}”")),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                h_flex()
                                    .id(SharedString::from(format!(
                                        "cite-pop-edit-{slot_tag}-{}",
                                        chip.id
                                    )))
                                    .h(px(22.0))
                                    .px(px(6.0))
                                    .rounded(px(5.0))
                                    .items_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover))
                                    .text_size(px(11.0))
                                    .text_color(p.text_secondary)
                                    .labeled("Edit citation")
                                    .on_click(move |_, win, cx| {
                                        cx.stop_propagation();
                                        comp_edit.update(cx, |c, cx| {
                                            c.close_popover_silent(cx);
                                            c.edit_citation_chip(&cid_edit, win, cx);
                                        });
                                    })
                                    .child("Edit"),
                            )
                            .child(
                                ghost_icon_button(
                                    format!("cite-pop-rm-{slot_tag}-{}", chip.id),
                                    IconName::Close,
                                    "Remove citation",
                                )
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    st_rm.update(cx, |s, cx| {
                                        s.remove_context_chip(&key_rm, &cid_rm, cx);
                                    });
                                }),
                            ),
                    ),
            )
            .when_some(comment, |col, body| {
                col.child(
                    div()
                        .w_full()
                        .min_w_0()
                        .whitespace_normal()
                        .text_size(px(11.5))
                        .line_height(px(16.0))
                        .text_color(p.accent_text)
                        .child(format!("Comment: {body}")),
                )
            });
        list = list.child(card);
    }

    popover_surface(p)
        .w(px(if narrow { 300.0 } else { 360.0 }))
        .max_w_full()
        .p(px(10.0))
        .gap(px(8.0))
        .child(
            h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(format!("Citations ({count})")),
                )
                .when(count > 0, |row| {
                    row.child(
                        h_flex()
                            .id(SharedString::from(format!("cite-clear-all-{slot_tag}")))
                            .h(px(22.0))
                            .px(px(6.0))
                            .rounded(px(5.0))
                            .items_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .text_size(px(11.5))
                            .text_color(p.text_muted)
                            .on_click(move |_, win, cx| {
                                cx.stop_propagation();
                                clear_st.update(cx, |s, cx| {
                                    s.clear_citation_chips(&clear_key, cx);
                                });
                                clear_comp.update(cx, |c, cx| c.close_popover(win, cx));
                            })
                            .child("Clear all"),
                    )
                }),
        )
        .child(list)
        .into_any_element()
}
