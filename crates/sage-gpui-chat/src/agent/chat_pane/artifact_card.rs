//! The card of an Artifact in a chat. A click opens the Artifact on the right.

mod cache;
mod model;
mod preview;
mod preview_view;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use gpui::{
    AnyElement, AppContext as _, Context, Div, FontWeight, ImageSource, InteractiveElement as _,
    IntoElement as _, ObjectFit, ParentElement as _, RenderImage, SharedString,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, Task, div, img,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_store::ItemProjection;
use sage_ui_model::TurnViewModel;

pub use self::cache::{
    ArtifactCardCache, MAX_CACHED_CARD_MODELS, collect_turn_artifact_cards_cached,
};
pub use self::model::{
    ArtifactCardMeta, ArtifactCardModel, ArtifactCardStatus, build_artifact_card_meta_map,
    collect_turn_artifact_cards, extract_artifact_card_model, is_artifact_card_item,
    is_hoisted_artifact_card_item, normalize_artifact_kind,
};
pub use self::preview::{ArtifactCardPreview, extract_artifact_preview};
use self::preview_view::render_card_preview;
use super::ChatPane;
use super::turn_ctx::TurnRenderCtx;
use crate::agent::artifact_surface::{
    ArtifactDragPayload, artifact_kind_icon, new_artifact_drag_ghost,
};
use sage_gpui_core::html_thumb_cache::HtmlThumbKey;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::PendingArtifactFocus;
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::{Labeled as _, words};

type SavedArtifacts = HashMap<String, ArtifactCardMeta>;
type CatalogKey = (sage_host_protocol::id::HostId, String, String, u64);

/// The saved Artifacts of the chat this pane shows, read again when one of them changes.
#[derive(Default)]
pub(crate) struct ArtifactCardCatalogCache {
    key: Option<CatalogKey>,
    entries: SavedArtifacts,
    loading: Option<(CatalogKey, Task<()>)>,
    cards: RefCell<ArtifactCardCache>,
    pub(super) revision: u64,
}

/// Zero-body metadata-only artifact card loader (`#1386`, 0 `read_artifact_with_versions` calls).
fn load_saved_artifacts(
    runtime: &BackendRuntime,
    host_id: sage_host_protocol::id::HostId,
    project_id: &str,
    chat_id: &str,
) -> Option<SavedArtifacts> {
    let saved = runtime
        .list_chat_artifacts_for_host(host_id, project_id, chat_id)
        .ok()?;
    let has_html = saved
        .iter()
        .any(|artifact| normalize_artifact_kind(artifact.kind.as_str()) == "HTML");
    let digests = if has_html {
        runtime
            .list_chat_artifact_content_digests_for_host(host_id, project_id, chat_id)
            .unwrap_or_default()
    } else {
        HashMap::new()
    };
    let saved = saved.into_iter().map(|artifact| {
        let kind = normalize_artifact_kind(artifact.kind.as_str());
        let language = artifact.language.filter(|it| !it.trim().is_empty());
        let html_content_hash = (kind == "HTML")
            .then(|| {
                digests
                    .get(&artifact.id)
                    .and_then(|sha| crate::agent::artifact_surface::hash_artifact_sha256_hex(sha))
            })
            .flatten();
        let meta = ArtifactCardMeta {
            html_content_hash,
            preview: None,
            id: artifact.id,
            title: artifact.title,
            kind,
            language,
            version: u32::try_from(artifact.version).ok().filter(|&v| v > 0),
        };
        (meta.id.clone(), meta)
    });
    Some(saved.collect())
}

impl ChatPane {
    pub(super) fn sync_artifact_card_cache(
        &mut self,
        chat_id: Option<&str>,
        project_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let cache = &mut self.artifact_card_cache;
        let (Some(project_id), Some(chat_id)) = (project_id, chat_id) else {
            *cache = Default::default();
            return;
        };
        let state = self.state.read(cx);
        let host_id = state.active_host_id();
        let revision = state.artifacts_revision;
        let is_wanted = |(host, project, chat, at): &CatalogKey| {
            *host == host_id && project == project_id && chat == chat_id && *at == revision
        };
        let loading = cache.loading.as_ref().map(|(key, _)| key);
        if cache.key.iter().chain(loading).any(is_wanted) {
            return;
        }
        let has_card = state.chat_pages.get(chat_id).is_some_and(|chat| {
            let mut turns = chat.page.turns.as_slice().iter();
            turns.any(|turn| turn.items.as_slice().iter().any(is_artifact_card_item))
        });
        if !has_card {
            return;
        }
        let key = (host_id, project_id.to_owned(), chat_id.to_owned(), revision);
        let overview = state.overview_artifacts.db.as_ref();
        if let Some(entry) = overview.filter(|e| {
            e.host_id == host_id
                && e.project_id == project_id
                && e.chat_id == chat_id
                && e.revision == revision
        }) {
            let entries = entry
                .items
                .iter()
                .map(|a| (a.id.clone(), ArtifactCardMeta::from_chat_artifact(a)))
                .collect();
            let next_rev = cache.revision.wrapping_add(1);
            *cache = ArtifactCardCatalogCache {
                key: Some(key),
                entries,
                loading: None,
                cards: RefCell::default(),
                revision: next_rev,
            };
            return;
        }
        let (runtime, wanted) = (state.runtime.clone(), key.clone());
        let load = cx.background_spawn(async move {
            load_saved_artifacts(&runtime, wanted.0, &wanted.1, &wanted.2)
        });
        let loaded = key.clone();
        let task = cx.spawn(async move |pane, cx| {
            let entries = load.await;
            let _ = pane.update(cx, |pane, cx| {
                pane.artifact_card_cache.loading = None;
                if let Some(entries) = entries
                    && pane.last_chat_id.as_ref() == Some(&loaded.2)
                {
                    pane.artifact_card_cache.entries = entries;
                    pane.artifact_card_cache.key = Some(loaded);
                    pane.artifact_card_cache.cards.get_mut().clear();
                    pane.artifact_card_cache.revision =
                        pane.artifact_card_cache.revision.wrapping_add(1);
                    cx.notify();
                }
            });
        });
        cache.loading = Some((key, task));
    }
}

static NOTHING_SAVED: LazyLock<SavedArtifacts> = LazyLock::new(HashMap::new);

pub(super) fn render_inline_artifact_card(
    item: &ItemProjection,
    ctx: &TurnRenderCtx<'_>,
) -> Option<AnyElement> {
    let model = if ctx.read_only {
        extract_artifact_card_model(item, &NOTHING_SAVED)
    } else {
        let cache = &ctx.pane_ref.artifact_card_cache;
        cache
            .cards
            .borrow_mut()
            .get_or_extract(item, &cache.entries)
    }?;
    Some(render_card(item.id.as_str(), &model, ctx))
}

pub(super) fn render_turn_artifact_cards(
    vm: &TurnViewModel,
    by_id: &HashMap<&str, (usize, &ItemProjection)>,
    ctx: &TurnRenderCtx<'_>,
) -> Vec<AnyElement> {
    let ids = vm.working_item_ids.iter();
    let ids = ids.filter(|id| vm.final_answer_id.as_ref() != Some(*id));
    let items = ids.filter_map(|id| by_id.get(id.as_str()).map(|&(_, item)| item));
    let items: Vec<&ItemProjection> = items.collect();
    let cards = if ctx.read_only {
        collect_turn_artifact_cards(&items, &NOTHING_SAVED)
    } else {
        let cache = &ctx.pane_ref.artifact_card_cache;
        let mut cards = cache.cards.borrow_mut();
        collect_turn_artifact_cards_cached(&items, &cache.entries, &mut cards)
    };
    cards
        .into_iter()
        .map(|(item, model)| render_card(item.id.as_str(), &model, ctx))
        .collect()
}

fn saved_thumb(model: &ArtifactCardModel, ctx: &TurnRenderCtx<'_>) -> Option<Arc<RenderImage>> {
    if model.kind != "HTML" {
        return None;
    }
    ctx.html_thumbs?.card_thumb(&HtmlThumbKey {
        chat_id: ctx.chat_id?.to_owned(),
        artifact_id: model.artifact_id.clone()?,
        content_hash: model.content_hash?,
        is_dark: ctx.palette.is_dark,
    })
}

fn render_card_icon(model: &ArtifactCardModel, ctx: &TurnRenderCtx<'_>) -> Div {
    let palette = ctx.palette;
    let (tile, color) = match model.status {
        ArtifactCardStatus::Failed => (palette.danger.opacity(0.12), palette.danger),
        ArtifactCardStatus::Stopped => (palette.fill_soft, palette.text_muted),
        _ => (palette.accent_surface, palette.accent_text),
    };
    let icon = artifact_kind_icon(model.kind, model.language.as_deref().unwrap_or(""));
    h_flex()
        .size(px(30.0))
        .flex_shrink_0()
        .justify_center()
        .rounded(px(8.0))
        .bg(tile)
        .child(Icon::new(icon).size(px(14.5)).text_color(color))
}

fn render_card(item_id: &str, model: &ArtifactCardModel, ctx: &TurnRenderCtx<'_>) -> AnyElement {
    let (slot_tag, palette) = (ctx.pane_ref.slot.tag(), ctx.palette);
    let (is_live, color) = match model.status {
        ArtifactCardStatus::Creating | ArtifactCardStatus::Updating => (true, palette.text_muted),
        ArtifactCardStatus::Completed | ArtifactCardStatus::Stopped => (false, palette.text_muted),
        ArtifactCardStatus::Failed => (false, palette.danger),
    };
    let artifact_id = model.artifact_id.as_deref();
    let selector = format!(
        "artifact-card-{slot_tag}-{}",
        artifact_id.unwrap_or(item_id)
    );
    let title_selector = format!("artifact-card-item-{slot_tag}-{item_id}");
    let title = words(13.0, palette.text_primary, model.title.clone())
        .debug_selector(move || title_selector)
        .font_weight(FontWeight::SEMIBOLD)
        .truncate();
    let subtitle = ctx.moving_text(&model.subtitle(), is_live, color);
    let version_pill = model
        .version
        .filter(|_| model.status == ArtifactCardStatus::Completed)
        .map(|v| {
            words(10.0, palette.accent_text, format!("v{v}"))
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(palette.accent_surface)
                .font_weight(FontWeight::SEMIBOLD)
                .flex_shrink_0()
        });
    let open_affordance = artifact_id.filter(|_| model.clickable).map(|_| {
        let open = words(11.5, palette.text_muted, "Open");
        let arrow = Icon::new(IconName::ChevronRight).size(px(13.0));
        h_flex()
            .flex_shrink_0()
            .gap(px(3.0))
            .children((!ctx.narrow_pane).then_some(open))
            .child(arrow.text_color(palette.text_muted))
    });
    let header = h_flex()
        .w_full()
        .min_w_0()
        .gap(px(9.0))
        .child(render_card_icon(model, ctx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(1.0))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap(px(6.0))
                        .child(title)
                        .children(version_pill),
                )
                .child(subtitle.text_size(ui_px(11.0)).truncate()),
        )
        .children(open_affordance);

    let html_thumb = (model.status != ArtifactCardStatus::Failed)
        .then(|| saved_thumb(model, ctx))
        .flatten()
        .map(|thumb| {
            let sel = format!("artifact-card-thumb-{item_id}");
            div()
                .debug_selector(move || sel)
                .w_full()
                .h(px(104.0))
                .rounded(px(8.0))
                .overflow_hidden()
                .border_1()
                .border_color(palette.hairline)
                .child(
                    img(ImageSource::Render(thumb))
                        .w_full()
                        .h(px(104.0))
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element()
        });
    let visual_body = html_thumb.or_else(|| {
        (model.status != ArtifactCardStatus::Failed)
            .then_some(model.preview.as_deref())
            .flatten()
            .map(|preview| render_card_preview(item_id, preview, ctx))
    });

    let (hover, hover_border) = (palette.row_hover, palette.accent.opacity(0.6));
    v_flex()
        .id(SharedString::from(format!("art-card-{slot_tag}-{item_id}")))
        .debug_selector(move || selector)
        .w_full()
        .max_w(px(460.0))
        .min_w_0()
        .p(px(10.0))
        .gap(px(8.0))
        .rounded(px(12.0))
        .bg(palette.subcard)
        .border_1()
        .border_color(palette.hairline_strong)
        .child(header)
        .children(visual_body)
        .when_some(artifact_id.filter(|_| model.clickable), |card, id| {
            let state = ctx.pane_ref.state.clone();
            let chat = ctx.chat_id.filter(|_| !ctx.read_only).map(str::to_owned);
            let focus = PendingArtifactFocus::Id(id.to_owned());
            let drag = ArtifactDragPayload {
                artifact_id: id.to_owned(),
                title: model.title.clone(),
                kind: model.kind.to_owned(),
                lang: model.language.clone().unwrap_or_default(),
                image: None,
            };
            let drag_palette = *palette;
            card.labeled(format!("Open artifact {}", model.title))
                .cursor_pointer()
                .hover(move |card| card.bg(hover).border_color(hover_border))
                .on_drag(drag, move |payload, _, _, cx| {
                    new_artifact_drag_ghost(payload, drag_palette, cx)
                })
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let focus = Some(focus.clone());
                    state.update(cx, |s, cx| {
                        s.open_chat_artifact_in_right_pane(chat.as_deref(), focus, cx);
                    });
                })
        })
        .into_any_element()
}
