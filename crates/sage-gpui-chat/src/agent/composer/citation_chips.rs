//! The quotes added to a message, as chips above its text. The rest is behind a `…` chip.

use gpui::{
    App, ElementId, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::button::Button;
use gpui_component::{IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::{ComposerPopover, ComposerView};
use sage_gpui_core::state::citation_format::quote_preview;
use sage_gpui_core::state::{
    CitationSource, ComposerCitationMeta, ComposerContextChip, PendingArtifactFocus, WorkbenchState,
};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{Labeled as _, ghost_icon_button, tinted_icon, words};

fn citation_tooltip(meta: &ComposerCitationMeta) -> String {
    let source = meta.source_label.as_ref();
    let source = source.map_or_else(String::new, |source| format!("{source}: "));
    let comment = meta.comment.as_ref();
    let comment = comment.map_or_else(String::new, |comment| format!("\nComment: {comment}"));
    format!("{source}\"{}\"{comment}", quote_preview(&meta.quote, 160))
}

pub(super) fn citations(
    chips: &[ComposerContextChip],
) -> Vec<(&ComposerContextChip, &ComposerCitationMeta)> {
    let quotes = chips.iter();
    quotes
        .filter_map(|chip| Some((chip, chip.citation.as_ref()?)))
        .collect()
}

pub(super) fn open_cited_artifact(id: String, state: &Entity<WorkbenchState>, cx: &mut App) {
    let focus = Some(PendingArtifactFocus::Id(id));
    state.update(cx, |s, cx| s.open_artifact_in_right_pane(focus, cx));
}

pub(super) fn remove_citation_button(
    id: impl Into<ElementId>,
    chip: &ComposerContextChip,
    chat_key: &str,
    state: &Entity<WorkbenchState>,
) -> Button {
    let (state, chat_key, chip) = (state.clone(), chat_key.to_owned(), chip.id.clone());
    ghost_icon_button(id, IconName::Close, "Remove citation").on_click(move |_, _, cx| {
        cx.stop_propagation();
        state.update(cx, |s, cx| s.remove_context_chip(&chat_key, &chip, cx));
    })
}

pub(super) struct CitationChipsRowProps<'a> {
    pub chips: &'a [ComposerContextChip],
    pub chat_key: &'a str,
    pub slot_tag: &'a str,
    pub narrow: bool,
    pub popover_open: bool,
}

pub(super) fn render_citation_chips_row(
    props: &CitationChipsRowProps<'_>,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
) -> impl IntoElement {
    let slot_tag = props.slot_tag;
    let citations = citations(props.chips);
    let (most_shown, quote_width) = if props.narrow { (1, 150.0) } else { (2, 220.0) };
    let hidden = citations.len().saturating_sub(most_shown);
    let has_more = hidden > 0
        || citations.iter().any(|(_, meta)| {
            meta.comment.is_some() || meta.source_label.is_some() || meta.quote.chars().count() > 36
        });
    let shows_comment = !props.narrow && citations.len() == 1;
    let resting = if palette.is_dark {
        palette.row_selected
    } else {
        palette.fill_soft
    };
    let hover = palette.row_hover;
    let chip_box = |id: String, selector: &'static str| {
        h_flex()
            .id(SharedString::from(id))
            .debug_selector(move || selector.into())
            .h(px(28.0))
            .rounded(px(9.0))
            .bg(resting)
            .border_1()
            .border_color(palette.hairline_strong)
            .cursor_pointer()
            .hover(move |chip| chip.bg(hover))
    };

    let shown = citations.iter().take(most_shown).map(|(chip, meta)| {
        let comment = meta.comment.as_deref();
        let icon_color = if comment.is_some() {
            palette.accent_text
        } else {
            palette.text_muted
        };
        let quote = quote_preview(&meta.quote, 56);
        let quote = words(12.0, palette.text_primary, quote)
            .max_w(px(quote_width))
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::MEDIUM);
        let dot = div()
            .size(px(5.0))
            .flex_shrink_0()
            .rounded_full()
            .bg(palette.accent);
        let comment_start = comment.filter(|_| shows_comment).map(|comment| {
            let comment = format!("· {}", quote_preview(comment, 28));
            words(11.5, palette.accent_text, comment)
                .max_w(px(110.0))
                .min_w_0()
                .truncate()
        });
        let remove_id = SharedString::from(format!("rm-cite-{slot_tag}-{}", chip.id));
        let (state_to_open, composer) = (state.clone(), composer.clone());
        let (chip_id, source) = (chip.id.clone(), meta.source);
        let artifact_id = meta.artifact_id.clone();
        chip_box(
            format!("cite-chip-{slot_tag}-{}", chip.id),
            "composer-citation-chip",
        )
        .pl(px(9.0))
        .pr(px(4.0))
        .gap(px(6.0))
        .labeled(citation_tooltip(meta))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            match (source, artifact_id.clone()) {
                (CitationSource::Artifact, Some(id)) => {
                    open_cited_artifact(id, &state_to_open, cx);
                }
                (CitationSource::Artifact, None) => composer.update(cx, |composer, cx| {
                    composer.toggle_popover(ComposerPopover::Citations, window, cx);
                }),
                (CitationSource::Transcript, _) => composer.update(cx, |composer, cx| {
                    composer.edit_citation_chip(&chip_id, window, cx);
                }),
            }
        })
        .child(tinted_icon(AssetIcon::MessageSquare, 12.0, icon_color))
        .child(quote)
        .children(comment.map(|_| dot))
        .children(comment_start)
        .child(remove_citation_button(
            remove_id,
            chip,
            props.chat_key,
            state,
        ))
    });
    let shown: Vec<_> = shown.collect();

    let more = has_more.then(|| {
        let composer = composer.clone();
        let count = words(11.5, palette.text_secondary, format!("+{hidden}"));
        chip_box(
            format!("cite-more-{slot_tag}"),
            "composer-citations-overflow",
        )
        .px(px(8.0))
        .gap(px(4.0))
        .justify_center()
        .when(props.popover_open, |chip| chip.bg(palette.row_hover))
        .labeled("Show all citations")
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            composer.update(cx, |composer, cx| {
                composer.toggle_popover(ComposerPopover::Citations, window, cx);
            });
        })
        .child(tinted_icon(
            IconName::Ellipsis,
            13.0,
            palette.text_secondary,
        ))
        .children((hidden > 0).then(|| count.font_weight(FontWeight::MEDIUM)))
    });
    h_flex()
        .id(SharedString::from(format!("comp-cite-row-{slot_tag}")))
        .debug_selector(|| "composer-citation-chips".into())
        .w_full()
        .flex_wrap()
        .gap(px(6.0))
        .px(px(12.0))
        .pt(px(10.0))
        .children(shown)
        .children(more)
}
