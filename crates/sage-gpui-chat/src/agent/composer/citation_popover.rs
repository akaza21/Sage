//! The list of every quote added to a message.

use gpui::{
    AnyElement, Div, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    prelude::FluentBuilder as _, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{h_flex, v_flex};

use super::ComposerView;
use super::citation_chips::{citations, open_cited_artifact, remove_citation_button};
use sage_gpui_core::popover::popover_surface;
use sage_gpui_core::state::citation_format::quote_preview;
use sage_gpui_core::state::{CitationSource, ComposerContextChip, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{Labeled as _, words};

fn text_button(
    id: String,
    label: &'static str,
    tip: &'static str,
    color: Hsla,
    hover: Hsla,
) -> Stateful<Div> {
    h_flex()
        .id(SharedString::from(id))
        .h(px(22.0))
        .px(px(6.0))
        .rounded(px(5.0))
        .cursor_pointer()
        .hover(move |button| button.bg(hover))
        .text_size(ui_px(11.0))
        .text_color(color)
        .labeled(tip)
        .child(label)
}

pub(super) fn render_citations_popover(
    chips: &[ComposerContextChip],
    chat_key: &str,
    slot_tag: &str,
    narrow: bool,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let citations = citations(chips);
    let count = citations.len();
    let hover = palette.row_hover;
    let wrapped = |size: f32, height: f32, color: Hsla, text: String| {
        words(size, color, text)
            .w_full()
            .min_w_0()
            .whitespace_normal()
            .line_height(ui_px(height))
    };
    let cards = citations.into_iter().map(|(chip, meta)| {
        let (state_to_open, composer) = (state.clone(), composer.clone());
        let button = |name: &str, label, tip| {
            let id = format!("cite-pop-{name}-{slot_tag}-{}", chip.id);
            text_button(id, label, tip, palette.text_secondary, hover)
        };
        let action = match (meta.source, meta.artifact_id.clone()) {
            (CitationSource::Artifact, None) => None,
            (CitationSource::Artifact, Some(artifact)) => {
                let open = button("open", "Open", "Open artifact");
                Some(open.on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    open_cited_artifact(artifact.clone(), &state_to_open, cx);
                    composer.update(cx, |composer, cx| composer.close_popover(window, cx));
                }))
            }
            (CitationSource::Transcript, _) => {
                let chip = chip.id.clone();
                let edit = button("edit", "Edit", "Edit citation");
                Some(edit.on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    composer.update(cx, |composer, cx| {
                        composer.close_popover_silent(cx);
                        composer.edit_citation_chip(&chip, window, cx);
                    });
                }))
            }
        };
        let source = meta.source_label.clone().map(|source| {
            words(10.5, palette.text_muted, source)
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
        });
        let quote = format!("“{}”", quote_preview(&meta.quote, 180));
        let comment = meta.comment.as_ref().map(|comment| {
            let comment = format!("Comment: {comment}");
            wrapped(11.5, 16.0, palette.accent_text, comment)
        });
        let remove_id = SharedString::from(format!("cite-pop-rm-{slot_tag}-{}", chip.id));
        v_flex()
            .w_full()
            .p(px(8.0))
            .gap(px(4.0))
            .rounded(px(8.0))
            .bg(palette.subcard)
            .border_1()
            .border_color(palette.hairline)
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
                            .children(source)
                            .child(wrapped(12.0, 16.5, palette.text_primary, quote)),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap(px(2.0))
                            .children(action)
                            .child(remove_citation_button(remove_id, chip, chat_key, state)),
                    ),
            )
            .children(comment)
    });
    let list = v_flex()
        .id(SharedString::from(format!("cite-pop-list-{slot_tag}")))
        .w_full()
        .max_h(px(240.0))
        .overflow_y_scrollbar()
        .gap(px(6.0))
        .children(cards);

    let title = words(12.0, palette.text_primary, format!("Citations ({count})"));
    let (state, composer, chat_key) = (state.clone(), composer.clone(), chat_key.to_owned());
    let clear = text_button(
        format!("cite-clear-all-{slot_tag}"),
        "Clear all",
        "Clear all citations",
        palette.text_muted,
        hover,
    )
    .on_click(move |_, window, cx| {
        cx.stop_propagation();
        state.update(cx, |s, cx| s.clear_citation_chips(&chat_key, cx));
        composer.update(cx, |composer, cx| composer.close_popover(window, cx));
    });
    popover_surface(palette)
        .w(px(if narrow { 300.0 } else { 360.0 }))
        .max_w_full()
        .p(px(10.0))
        .gap(px(8.0))
        .child(
            h_flex()
                .w_full()
                .justify_between()
                .child(title.font_weight(FontWeight::SEMIBOLD))
                .when(count > 0, |row| row.child(clear)),
        )
        .child(list)
        .into_any_element()
}
