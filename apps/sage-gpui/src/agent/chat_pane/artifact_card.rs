//! Cross-harness clickable inline Artifact summary cards (`ARTIFACT-INLINE-CARD-1`) with
//! miniature cached HTML JPEG preview thumbnails and right-pane focus routing.

mod model;

use std::collections::HashMap;

use gpui::{
    AnyElement, Entity, FontWeight, ImageSource, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_store::ItemProjection;
use sage_ui_model::TurnViewModel;

pub use self::model::{
    ArtifactCardModel, ArtifactCardStatus, collect_turn_artifact_cards,
    extract_artifact_card_model, is_artifact_card_item, is_hoisted_artifact_card_item,
    normalize_artifact_kind,
};
use super::shimmer::render_shimmer_text;
use super::tool_rows::shimmer_glow;
use crate::agent::artifact_surface::{ChatArtifact, artifact_kind_icon};
use crate::mermaid::viewers::html_thumb_cache::{HtmlThumbCache, HtmlThumbKey};
use crate::state::{PendingArtifactFocus, WorkbenchState};
use crate::theme::SagePalette;

#[derive(Default)]
pub(super) struct ArtifactCardRenderCtx<'a> {
    pub chat_id: Option<&'a str>,
    pub catalog: &'a [ChatArtifact],
    pub thumb_cache: Option<&'a HtmlThumbCache>,
    pub narrow_pane: bool,
}

pub(super) fn render_inline_artifact_card(
    slot_tag: &str,
    item: &ItemProjection,
    shimmer_phase: f32,
    ctx: &ArtifactCardRenderCtx<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let model = extract_artifact_card_model(item, ctx.catalog)?;
    Some(render_card(
        slot_tag,
        item.id.as_str(),
        &model,
        shimmer_phase,
        ctx,
        state,
        palette,
    ))
}

pub(super) fn render_turn_artifact_cards(
    slot_tag: &str,
    vm: &TurnViewModel,
    by_id: &HashMap<&str, (usize, &ItemProjection)>,
    shimmer_phase: f32,
    ctx: &ArtifactCardRenderCtx<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Vec<AnyElement> {
    let items: Vec<&ItemProjection> = vm
        .working_item_ids
        .iter()
        .filter(|wid| vm.final_answer_id.as_ref() != Some(*wid))
        .filter_map(|wid| by_id.get(wid.as_str()).map(|&(_, item)| item))
        .collect();
    collect_turn_artifact_cards(&items, ctx.catalog)
        .into_iter()
        .map(|(item, model)| {
            render_card(
                slot_tag,
                item.id.as_str(),
                &model,
                shimmer_phase,
                ctx,
                state,
                palette,
            )
        })
        .collect()
}

fn render_card_lead(
    item_id: &str,
    model: &ArtifactCardModel,
    ctx: &ArtifactCardRenderCtx<'_>,
    p: &SagePalette,
) -> AnyElement {
    let html_thumb = (model.kind == "HTML")
        .then(|| {
            ctx.chat_id
                .zip(model.artifact_id.as_deref())
                .zip(model.content_hash)
                .and_then(|((cid, aid), hash)| {
                    let key = HtmlThumbKey {
                        chat_id: cid.to_owned(),
                        artifact_id: aid.to_owned(),
                        content_hash: hash,
                        is_dark: p.is_dark,
                    };
                    ctx.thumb_cache.and_then(|c| c.card_thumb(&key))
                })
        })
        .flatten();
    if let Some(thumb) = html_thumb {
        let thumb_sel = format!("artifact-card-thumb-{item_id}");
        return div()
            .debug_selector(move || thumb_sel)
            .w(px(56.0))
            .h(px(36.0))
            .flex_shrink_0()
            .rounded(px(6.0))
            .overflow_hidden()
            .border_1()
            .border_color(p.hairline)
            .child(
                img(ImageSource::Render(thumb))
                    .w(px(56.0))
                    .h(px(36.0))
                    .object_fit(ObjectFit::Cover),
            )
            .into_any_element();
    }
    let (tile_bg, icon_color) = match model.status {
        ArtifactCardStatus::Failed => (p.danger.opacity(0.12), p.danger),
        ArtifactCardStatus::Stopped => (p.warning.opacity(0.12), p.warning),
        _ => (p.accent_surface, p.accent_text),
    };
    let icon = artifact_kind_icon(model.kind, model.language.as_deref().unwrap_or(""));
    h_flex()
        .w(px(32.0))
        .h(px(32.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(8.0))
        .bg(tile_bg)
        .child(Icon::new(icon).size(px(15.0)).text_color(icon_color))
        .into_any_element()
}

fn render_card(
    slot_tag: &str,
    item_id: &str,
    model: &ArtifactCardModel,
    shimmer_phase: f32,
    ctx: &ArtifactCardRenderCtx<'_>,
    state: &Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let live = matches!(
        model.status,
        ArtifactCardStatus::Creating | ArtifactCardStatus::Updating
    );
    let sub_color = match model.status {
        ArtifactCardStatus::Failed => p.danger,
        ArtifactCardStatus::Stopped => p.warning,
        _ => p.text_muted,
    };
    let subtitle = model.subtitle();
    let selector = format!(
        "artifact-card-{slot_tag}-{}",
        model.artifact_id.as_deref().unwrap_or(item_id)
    );
    let aria = format!("Open artifact {}", model.title);
    let click_target = model.clickable.then(|| model.artifact_id.clone()).flatten();
    let (row_hover, border_hover, st_click) = (p.row_hover, p.accent.opacity(0.6), state.clone());
    h_flex()
        .id(SharedString::from(format!("art-card-{slot_tag}-{item_id}")))
        .debug_selector(move || selector)
        .w_full()
        .max_w(px(420.0))
        .min_w_0()
        .px(px(10.0))
        .py(px(8.0))
        .gap(px(10.0))
        .items_center()
        .rounded(px(12.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline_strong)
        .when_some(click_target, move |card, aid| {
            let tip = aria.clone();
            card.aria_label(aria)
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .cursor_pointer()
                .hover(move |s| s.bg(row_hover).border_color(border_hover))
                .on_click(move |_, _, cx| {
                    let focus = PendingArtifactFocus::Id(aid.clone());
                    st_click.update(cx, |s, cx| s.open_artifact_in_right_pane(Some(focus), cx));
                })
        })
        .child(render_card_lead(item_id, model, ctx, p))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .truncate()
                        .child(model.title.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(sub_color)
                        .truncate()
                        .child(render_shimmer_text(
                            &subtitle,
                            live,
                            shimmer_phase,
                            sub_color,
                            shimmer_glow(p),
                        )),
                ),
        )
        .when(model.clickable, |card| {
            card.child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(3.0))
                    .when(!ctx.narrow_pane, |r| {
                        r.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.text_muted)
                                .child("Open"),
                        )
                    })
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(13.0))
                            .text_color(p.text_muted),
                    ),
            )
        })
        .into_any_element()
}
