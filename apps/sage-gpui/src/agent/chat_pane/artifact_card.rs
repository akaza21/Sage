//! Cross-harness clickable inline Artifact summary cards (`ARTIFACT-INLINE-CARD-1`) with
//! per-pane memoized metadata lookup, miniature HTML JPEG previews, and split-pane focus routing.

mod model;

use std::collections::HashMap;

use gpui::{
    AnyElement, Context, Entity, FontWeight, ImageSource, InteractiveElement as _, IntoElement,
    ObjectFit, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Task, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_acp_store::ItemProjection;
use sage_core::artifacts::ArtifactKind;
use sage_ui_model::TurnViewModel;

pub use self::model::{
    ArtifactCardMeta, ArtifactCardModel, ArtifactCardStatus, build_artifact_card_meta_map,
    collect_turn_artifact_cards, extract_artifact_card_model, is_artifact_card_item,
    is_hoisted_artifact_card_item, normalize_artifact_kind,
};
use super::ChatPane;
use super::shimmer::render_shimmer_text;
use super::tool_rows::shimmer_glow;
use crate::agent::artifact_surface::{artifact_kind_icon, hash_artifact_text};
use crate::mermaid::viewers::html_thumb_cache::{HtmlThumbCache, HtmlThumbKey};
use crate::runtime::BackendRuntime;
use crate::state::{PendingArtifactFocus, WorkbenchState};
use crate::theme::SagePalette;

/// Per-pane memoized DB artifact metadata cache keyed by `(project_id, chat_id, artifacts_rev)`.
/// Avoids rebuilding/cloning/hashing catalogs on streaming deltas or shimmer ticks (`A2`) and
/// isolates each split pane to its own `chat_id` (`A3`).
#[derive(Default)]
pub(crate) struct ArtifactCardCatalogCache {
    key: Option<(String, String, u64, bool)>,
    entries: HashMap<String, ArtifactCardMeta>,
    pending_key: Option<(String, String, u64)>,
    load_task: Option<Task<()>>,
}

impl ArtifactCardCatalogCache {
    pub(crate) fn clear(&mut self) {
        (self.key, self.pending_key, self.load_task) = (None, None, None);
        self.entries.clear();
    }

    pub(crate) fn entries(&self) -> &HashMap<String, ArtifactCardMeta> {
        &self.entries
    }
}

fn load_chat_artifact_card_meta(
    runtime: &BackendRuntime,
    project_id: &str,
    chat_id: &str,
) -> Option<HashMap<String, ArtifactCardMeta>> {
    let summaries = runtime.list_chat_artifacts(project_id, chat_id).ok()?;
    let mut map = HashMap::with_capacity(summaries.len());
    for s in summaries {
        let kind = normalize_artifact_kind(s.kind.as_str());
        let html_content_hash = (s.kind == ArtifactKind::Html)
            .then(|| {
                runtime
                    .read_artifact_with_versions(project_id, chat_id, &s.id, None)
                    .ok()
                    .map(|rec| hash_artifact_text(&rec.content))
            })
            .flatten();
        map.insert(
            s.id.clone(),
            ArtifactCardMeta {
                id: s.id,
                title: s.title,
                kind,
                language: s.language.filter(|l| !l.trim().is_empty()),
                html_content_hash,
            },
        );
    }
    Some(map)
}

impl ChatPane {
    /// Lazily refreshes this pane's `ArtifactCardCatalogCache` for its own `(project_id, chat_id)`
    /// ONLY when this pane's loaded turns actually contain artifact mutation tool calls (`A2`, `A3`).
    pub(super) fn sync_artifact_card_cache(
        &mut self,
        chat_id: Option<&str>,
        project_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let (Some(pid), Some(cid)) = (project_id, chat_id) else {
            if !self.artifact_card_cache.entries.is_empty()
                || self.artifact_card_cache.key.is_some()
            {
                self.artifact_card_cache.clear();
            }
            return;
        };
        let (has_cards, rev, overview_match, runtime) = {
            let s = self.state.read(cx);
            let has_cards = s.chat_pages.get(cid).is_some_and(|loaded| {
                loaded
                    .page
                    .turns
                    .as_slice()
                    .iter()
                    .any(|t| t.items.as_slice().iter().any(is_artifact_card_item))
            });
            let rev = s.artifacts_revision;
            let ov_match = s
                .overview_artifacts
                .db
                .as_ref()
                .is_some_and(|(p, c, r, _, _)| p == pid && c == cid && *r == rev);
            (has_cards, rev, ov_match, s.runtime.clone())
        };
        if !has_cards {
            return;
        }
        let target_key = (pid.to_owned(), cid.to_owned(), rev, overview_match);
        if self.artifact_card_cache.key.as_ref() == Some(&target_key) {
            return;
        }
        if overview_match {
            let entries = self
                .state
                .read(cx)
                .overview_artifacts
                .db
                .as_ref()
                .map(|(_, _, _, items, _)| build_artifact_card_meta_map(items))
                .unwrap_or_default();
            self.artifact_card_cache.entries = entries;
            self.artifact_card_cache.key = Some(target_key);
            (
                self.artifact_card_cache.pending_key,
                self.artifact_card_cache.load_task,
            ) = (None, None);
            return;
        }
        let req_key = (pid.to_owned(), cid.to_owned(), rev);
        if self.artifact_card_cache.pending_key.as_ref() == Some(&req_key) {
            return;
        }
        self.artifact_card_cache.pending_key = Some(req_key.clone());
        let (pid_bg, cid_bg) = (pid.to_owned(), cid.to_owned());
        self.artifact_card_cache.load_task = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { load_chat_artifact_card_meta(&runtime, &pid_bg, &cid_bg) })
                .await;
            let _ = this.update(cx, |pane, cx| {
                pane.artifact_card_cache.load_task = None;
                if pane.artifact_card_cache.pending_key.as_ref() == Some(&req_key) {
                    pane.artifact_card_cache.pending_key = None;
                }
                if pane.last_chat_id.as_deref() == Some(req_key.1.as_str())
                    && let Some(map) = loaded
                {
                    pane.artifact_card_cache.entries = map;
                    pane.artifact_card_cache.key =
                        Some((req_key.0.clone(), req_key.1.clone(), req_key.2, false));
                    cx.notify();
                }
            });
        }));
    }
}

#[derive(Default)]
pub(super) struct ArtifactCardRenderCtx<'a> {
    pub chat_id: Option<&'a str>,
    pub catalog: Option<&'a HashMap<String, ArtifactCardMeta>>,
    pub thumb_cache: Option<&'a HtmlThumbCache>,
    pub narrow_pane: bool,
}

static EMPTY_META: std::sync::OnceLock<HashMap<String, ArtifactCardMeta>> =
    std::sync::OnceLock::new();

fn meta_map<'a>(ctx: &'a ArtifactCardRenderCtx<'a>) -> &'a HashMap<String, ArtifactCardMeta> {
    ctx.catalog
        .unwrap_or_else(|| EMPTY_META.get_or_init(HashMap::new))
}

pub(super) fn render_inline_artifact_card(
    slot_tag: &str,
    item: &ItemProjection,
    shimmer_phase: f32,
    ctx: &ArtifactCardRenderCtx<'_>,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> Option<AnyElement> {
    let model = extract_artifact_card_model(item, meta_map(ctx))?;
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
    collect_turn_artifact_cards(&items, meta_map(ctx))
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
    let item_sel = format!("artifact-card-item-{slot_tag}-{item_id}");
    let aria = format!("Open artifact {}", model.title);
    let click_target = model.clickable.then(|| model.artifact_id.clone()).flatten();
    let click_chat = ctx.chat_id.map(str::to_owned);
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
            let cid = click_chat.clone();
            card.aria_label(aria)
                .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                .cursor_pointer()
                .hover(move |s| s.bg(row_hover).border_color(border_hover))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let focus = PendingArtifactFocus::Id(aid.clone());
                    st_click.update(cx, |s, cx| {
                        s.open_chat_artifact_in_right_pane(cid.as_deref(), Some(focus), cx);
                    });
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
                        .debug_selector(move || item_sel)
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
