//! Scroll pagination controls and zero-clone attachment media resolution (`S-61`, `S-73`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, Image, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::ItemContent;
use sage_ui_model::project_chat_page;

use super::super::composer::native_picker::{
    lookup_attached_image_name, lookup_attached_image_name_for_data_url,
};
use super::ChatPane;
use super::earlier_turns::{
    LOAD_ERROR_BACKOFF_SECS, MAX_EARLIER_WINDOW_PAGES, PendingScrollRestore,
    SCROLL_BOTTOM_RELOAD_THRESHOLD_PX, SCROLL_TOP_LOAD_THRESHOLD_PX,
};
use super::image_cache::{
    CollectedImage, collect_turn_images_cached, resolve_cached_data_url_in, resolve_cached_image,
};
use crate::theme::SagePalette;

pub(super) struct LoadEarlierRowProps<'a> {
    pub slot_tag: &'a str,
    pub loading: bool,
    pub load_error: Option<&'a str>,
    pub project_id: String,
    pub chat_id: String,
    pub cursor: Option<PageCursor>,
}

pub(super) fn render_load_earlier_turns_row(
    props: LoadEarlierRowProps<'_>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let LoadEarlierRowProps {
        slot_tag,
        loading,
        load_error,
        project_id,
        chat_id,
        cursor,
    } = props;
    let click_pane = pane.clone();
    let hover = palette.row_hover;
    let label = if loading {
        "Loading earlier turns…".to_owned()
    } else if let Some(err) = load_error {
        format!("{err} · Retry")
    } else {
        "Load earlier turns".to_owned()
    };
    let icon = if loading {
        IconName::LoaderCircle
    } else if load_error.is_some() {
        IconName::CircleAlert
    } else {
        IconName::ChevronUp
    };
    let icon_color = if load_error.is_some() {
        palette.warning
    } else {
        palette.text_muted
    };
    div()
        .flex_shrink_0()
        .w_full()
        .max_w(px(744.0))
        .mx_auto()
        .px(px(16.0))
        .flex()
        .justify_center()
        .child(
            h_flex()
                .id(SharedString::from(format!("load-earlier-{slot_tag}")))
                .h(px(28.0))
                .px(px(12.0))
                .gap(px(6.0))
                .items_center()
                .rounded_full()
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline_strong)
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .when(!loading && cursor.is_some(), |btn| {
                    btn.cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(move |_, _, cx| {
                            if let Some(cur) = cursor.clone() {
                                let pid = project_id.clone();
                                let cid = chat_id.clone();
                                click_pane.update(cx, |this, cx| {
                                    this.load_earlier_turns(pid, cid, cur, cx);
                                });
                            }
                        })
                })
                .child(Icon::new(icon).size(px(12.5)).text_color(icon_color))
                .child(label),
        )
        .into_any_element()
}

pub(super) fn render_jump_to_latest_row(
    slot_tag: &str,
    loading_newer: bool,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let click_pane = pane.clone();
    let hover = palette.row_hover;
    let label = if loading_newer {
        "Loading newer turns…"
    } else {
        "Jump to latest messages"
    };
    div()
        .flex_shrink_0()
        .w_full()
        .max_w(px(744.0))
        .mx_auto()
        .px(px(16.0))
        .flex()
        .justify_center()
        .child(
            h_flex()
                .id(SharedString::from(format!("jump-latest-{slot_tag}")))
                .h(px(28.0))
                .px(px(12.0))
                .gap(px(6.0))
                .items_center()
                .rounded_full()
                .bg(palette.subcard)
                .border_1()
                .border_color(palette.hairline_strong)
                .text_size(px(12.0))
                .text_color(palette.text_secondary)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    click_pane.update(cx, |this, cx| this.jump_to_latest_turns(cx));
                })
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(12.5))
                        .text_color(palette.text_muted),
                )
                .child(label),
        )
        .into_any_element()
}

pub(super) struct ResolvedTurnMedia {
    pub viewed_images: Vec<Vec<CollectedImage>>,
    pub resolved_images: Vec<Vec<Option<Arc<Image>>>>,
    pub attachments: Vec<Vec<Option<Arc<Image>>>>,
    pub attachment_names: Vec<Vec<Option<String>>>,
}

/// Pre-resolves viewed images, decoded attachment thumbnails, and cached attachment filenames
/// across all loaded chronological turns with zero per-frame data URL cloning (`S-73`).
pub(super) fn resolve_chronological_turn_media(
    pane_ref: &mut ChatPane,
    chat_id: Option<&str>,
    active_pid: Option<&str>,
    cx: &mut Context<ChatPane>,
) -> ResolvedTurnMedia {
    let state_handle = pane_ref.state.clone();
    let mut viewed_images: Vec<Vec<CollectedImage>> = Vec::new();
    let mut attachments: Vec<Vec<Option<Arc<Image>>>> = Vec::new();
    let mut attachment_names: Vec<Vec<Option<String>>> = Vec::new();

    {
        let s = state_handle.read(cx);
        if let Some(chat) = chat_id.and_then(|id| s.chat_pages.get(id)) {
            let earlier = &pane_ref.earlier_turns;
            let image_cache = &mut pane_ref.image_cache;
            let image_cache_order = &mut pane_ref.image_cache_order;
            let name_cache = &mut pane_ref.attachment_name_cache;

            for (vm, proj, _) in earlier.chronological_turns(chat) {
                let imgs = collect_turn_images_cached(
                    proj.items.as_slice(),
                    vm.attachment_item_ids.as_slice(),
                    image_cache,
                    image_cache_order,
                );
                let mut turn_atts = Vec::with_capacity(vm.attachment_item_ids.len());
                let mut turn_names = Vec::with_capacity(vm.attachment_item_ids.len());
                for (idx, aid) in vm.attachment_item_ids.iter().enumerate() {
                    let Some(item) = proj.items.as_slice().iter().find(|it| &it.id == aid) else {
                        continue;
                    };
                    let ItemContent::Image { data_url, .. } = &item.content else {
                        continue;
                    };
                    let url_str = data_url.as_str();
                    let cache_key = format!("att-img-{}", aid.as_str());
                    let decoded = resolve_cached_data_url_in(
                        image_cache,
                        image_cache_order,
                        &cache_key,
                        url_str,
                    );
                    let name =
                        name_cache.resolve_or_insert(aid.as_str(), idx, url_str.len(), || {
                            match decoded.as_ref() {
                                Some(img) => lookup_attached_image_name(img.bytes()),
                                None => lookup_attached_image_name_for_data_url(url_str),
                            }
                        });
                    turn_atts.push(decoded);
                    turn_names.push(name);
                }
                viewed_images.push(imgs);
                attachments.push(turn_atts);
                attachment_names.push(turn_names);
            }
        }
    }

    let resolved_images: Vec<Vec<Option<Arc<Image>>>> = viewed_images
        .iter()
        .map(|imgs| {
            imgs.iter()
                .map(|img_item| resolve_cached_image(pane_ref, img_item, active_pid, cx))
                .collect()
        })
        .collect();
    ResolvedTurnMedia {
        viewed_images,
        resolved_images,
        attachments,
        attachment_names,
    }
}

impl ChatPane {
    pub(super) fn maybe_load_on_scroll(&mut self, cx: &mut Context<Self>) {
        let max_y = f32::from(self.scroll_handle.max_offset().y).abs();
        if max_y <= 1.0 {
            return;
        }
        let cur_y = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
        let Some(cid) = self.last_chat_id.clone() else {
            return;
        };
        let now = Instant::now();
        if cur_y <= SCROLL_TOP_LOAD_THRESHOLD_PX
            && self.earlier_turns.can_auto_load_older(now)
            && !self.follow_bottom.is_following()
        {
            let target = {
                let s = self.state.read(cx);
                s.chat_pages.get(&cid).and_then(|loaded| {
                    let cursor = self.earlier_turns.effective_next_cursor(&loaded.page)?;
                    Some((
                        loaded.page.project_id.as_str().to_owned(),
                        loaded.page.chat_id.as_str().to_owned(),
                        cursor,
                    ))
                })
            };
            if let Some((pid, chat_id, cursor)) = target {
                self.load_earlier_turns(pid, chat_id, cursor, cx);
                return;
            }
        }
        if (max_y - cur_y) <= SCROLL_BOTTOM_RELOAD_THRESHOLD_PX
            && self.earlier_turns.has_newer_unloaded()
            && self.earlier_turns.can_auto_load_newer(now)
        {
            self.load_newer_turns(cx);
        }
    }

    pub(super) fn load_earlier_turns(
        &mut self,
        project_id: String,
        chat_id: String,
        cursor: PageCursor,
        cx: &mut Context<Self>,
    ) {
        if self.earlier_turns.loading {
            return;
        }
        self.earlier_turns.loading = true;
        self.earlier_turns.clear_load_older_error();
        let runtime = self.state.read(cx).runtime.clone();
        let expected_chat_id = chat_id.clone();
        let req_cursor = cursor.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    let pid = SageProjectId::parse(&project_id).ok()?;
                    let cid = SageChatId::parse(&chat_id).ok()?;
                    let page = runtime.acp().load_chat_page(pid, cid, Some(cursor)).ok()?;
                    let vm = project_chat_page(&page);
                    Some((page, vm))
                })
                .await;

            let _ = this.update(cx, |pane, cx| {
                if pane.last_chat_id.as_deref() != Some(expected_chat_id.as_str()) {
                    return;
                }
                pane.earlier_turns.loading = false;
                if let Some((page, vm)) = fetched {
                    let prev_max_y = f32::from(pane.scroll_handle.max_offset().y).abs();
                    let prev_offset_y = f32::from(pane.scroll_handle.offset().y);
                    let had_turns = !page.turns.as_slice().is_empty();
                    pane.earlier_turns
                        .push_older_page(req_cursor, page, vm, false);
                    if had_turns {
                        pane.follow_bottom.pause();
                        let trim_bottom = pane.earlier_turns.pages.len() > MAX_EARLIER_WINDOW_PAGES;
                        pane.earlier_turns.pending_scroll_restore =
                            Some(PendingScrollRestore::AfterTopPrepend {
                                prev_max_y,
                                prev_offset_y,
                                trim_bottom,
                            });
                    }
                } else {
                    pane.earlier_turns.record_load_older_error(
                        "Couldn't load earlier turns".to_owned(),
                        Instant::now(),
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn load_newer_turns(&mut self, cx: &mut Context<Self>) {
        if self.earlier_turns.loading_newer
            || !self.earlier_turns.has_newer_unloaded()
            || self.earlier_turns.newer_history_truncated
        {
            return;
        }
        let Some(cursor) = self.earlier_turns.unloaded_newer_cursors.pop() else {
            self.earlier_turns.reattach_live_newest(false);
            if self.earlier_turns.pages.len() >= MAX_EARLIER_WINDOW_PAGES {
                self.earlier_turns.pending_scroll_restore =
                    Some(PendingScrollRestore::AfterBottomAppendTrimTop {
                        keep_live_slot: true,
                    });
            }
            cx.notify();
            return;
        };
        let Some(cid) = self.last_chat_id.clone() else {
            return;
        };
        let Some((project_id, chat_id, runtime)) = ({
            let s = self.state.read(cx);
            s.chat_pages.get(&cid).map(|loaded| {
                (
                    loaded.page.project_id.as_str().to_owned(),
                    loaded.page.chat_id.as_str().to_owned(),
                    s.runtime.clone(),
                )
            })
        }) else {
            return;
        };
        self.earlier_turns.loading_newer = true;
        let expected_chat_id = chat_id.clone();
        let req_cursor = cursor.clone();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    let pid = SageProjectId::parse(&project_id).ok()?;
                    let cid = SageChatId::parse(&chat_id).ok()?;
                    let page = runtime.acp().load_chat_page(pid, cid, Some(cursor)).ok()?;
                    let vm = project_chat_page(&page);
                    Some((page, vm))
                })
                .await;

            let _ = this.update(cx, |pane, cx| {
                if pane.last_chat_id.as_deref() != Some(expected_chat_id.as_str()) {
                    return;
                }
                pane.earlier_turns.loading_newer = false;
                if let Some((page, vm)) = fetched {
                    pane.earlier_turns
                        .push_reloaded_newer_page(req_cursor, page, vm, false);
                    if pane.earlier_turns.pages.len() > MAX_EARLIER_WINDOW_PAGES {
                        pane.earlier_turns.pending_scroll_restore =
                            Some(PendingScrollRestore::AfterBottomAppendTrimTop {
                                keep_live_slot: false,
                            });
                    }
                } else {
                    pane.earlier_turns.unloaded_newer_cursors.push(req_cursor);
                    pane.earlier_turns.load_newer_retry_at =
                        Some(Instant::now() + Duration::from_secs(LOAD_ERROR_BACKOFF_SECS));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn jump_to_latest_turns(&mut self, cx: &mut Context<Self>) {
        self.earlier_turns.clear();
        self.follow_bottom.reset();
        self.scroll_handle.scroll_to_bottom();
        cx.notify();
    }
}
