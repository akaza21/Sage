//! Bounded composer-anchored popover listing every staged citation with edit/open, remove,
//! and clear-all controls.

use gpui::{
    AnyElement, App, ClickEvent, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, h_flex, v_flex};

use super::ComposerView;
use crate::agent::chat_pane::annotations::truncate_quote_preview;
use crate::popover::popover_surface;
use crate::state::{CitationSource, ComposerContextChip, PendingArtifactFocus, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{Labeled as _, ghost_icon_button};

fn cite_action_pill(
    id: String,
    label: &'static str,
    tip: &'static str,
    hover: Hsla,
    color: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .id(SharedString::from(id))
        .h(px(22.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .items_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .text_size(px(11.0))
        .text_color(color)
        .labeled(tip)
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

/// Bounded composer-anchored popover listing every staged citation with edit/open, remove, and clear.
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
        let (st_rm, st_open, comp_edit) = (state.clone(), state.clone(), composer.clone());
        let (key_rm, cid_rm, cid_edit) = (chat_key.to_owned(), chip.id.clone(), chip.id.clone());
        let quote = truncate_quote_preview(&meta.quote, 180);
        let source_lbl = meta.source_label.clone();
        let comment = meta.comment.clone();
        let action_btn = if meta.source == CitationSource::Artifact {
            meta.artifact_id.clone().map(|aid| {
                cite_action_pill(
                    format!("cite-pop-open-{slot_tag}-{}", chip.id),
                    "Open",
                    "Open artifact",
                    hover,
                    p.text_secondary,
                    move |_, win, cx| {
                        cx.stop_propagation();
                        st_open.update(cx, |s, cx| {
                            s.open_artifact_in_right_pane(
                                Some(PendingArtifactFocus::Id(aid.clone())),
                                cx,
                            );
                        });
                        comp_edit.update(cx, |c, cx| c.close_popover(win, cx));
                    },
                )
            })
        } else {
            Some(cite_action_pill(
                format!("cite-pop-edit-{slot_tag}-{}", chip.id),
                "Edit",
                "Edit citation",
                hover,
                p.text_secondary,
                move |_, win, cx| {
                    cx.stop_propagation();
                    comp_edit.update(cx, |c, cx| {
                        c.close_popover_silent(cx);
                        c.edit_citation_chip(&cid_edit, win, cx);
                    });
                },
            ))
        };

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
                            .when_some(action_btn, |row, btn| row.child(btn))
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
                    row.child(cite_action_pill(
                        format!("cite-clear-all-{slot_tag}"),
                        "Clear all",
                        "Clear all citations",
                        hover,
                        p.text_muted,
                        move |_, win, cx| {
                            cx.stop_propagation();
                            clear_st.update(cx, |s, cx| s.clear_citation_chips(&clear_key, cx));
                            clear_comp.update(cx, |c, cx| c.close_popover(win, cx));
                        },
                    ))
                }),
        )
        .child(list)
        .into_any_element()
}
