//! Bounded transcript pagination (`S-61`): loads older SQLite turn pages off the UI thread via
//! `runtime.acp().load_chat_page(...)`, prepends them chronologically with deduplication, and
//! preserves the user's scroll position seamlessly.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Entity, Image, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::{AcpChatPage, ItemContent, TurnProjection};
use sage_ui_model::{ChatViewModel, TurnViewModel, project_chat_page};

use super::super::composer::native_picker::{
    lookup_attached_image_name, lookup_attached_image_name_for_data_url,
};
use super::ChatPane;
use super::images_strip::{
    CollectedImage, collect_turn_images, resolve_cached_data_url, resolve_cached_image,
};
use crate::state::LoadedChat;
use crate::theme::SagePalette;

pub(super) const MAX_EARLIER_TURN_PAGES: usize = 10;

/// Disposable per-pane state for loaded older transcript pages (strictly bounded and cleared on
/// chat switch).
#[derive(Default)]
pub(super) struct EarlierTurnsState {
    pub pages: Vec<(AcpChatPage, ChatViewModel)>,
    pub next_cursor: Option<PageCursor>,
    pub has_loaded_any: bool,
    pub loading: bool,
    pub revision: u64,
    pub pending_scroll_restore: Option<(f32, f32)>,
}

impl EarlierTurnsState {
    pub(super) fn clear(&mut self) {
        self.pages.clear();
        self.next_cursor = None;
        self.has_loaded_any = false;
        self.loading = false;
        self.revision = self.revision.wrapping_add(1);
        self.pending_scroll_restore = None;
    }

    pub(super) fn effective_next_cursor(&self, newest_page: &AcpChatPage) -> Option<PageCursor> {
        if self.pages.len() >= MAX_EARLIER_TURN_PAGES {
            return None;
        }
        if self.has_loaded_any {
            self.next_cursor.clone()
        } else {
            newest_page.next_cursor.clone()
        }
    }

    pub(super) fn has_load_button(&self, newest_page: &AcpChatPage) -> bool {
        self.loading || self.effective_next_cursor(newest_page).is_some()
    }

    /// Returns all loaded turns (older pages + newest page) in chronological (oldest-first)
    /// order, deduplicating turn IDs so newer projections always win.
    pub(super) fn chronological_turns<'a>(
        &'a self,
        newest: &'a LoadedChat,
    ) -> Vec<(&'a TurnViewModel, &'a TurnProjection, bool)> {
        let mut seen: HashSet<&'a str> = HashSet::new();
        let mut newest_first: Vec<(&'a TurnViewModel, &'a TurnProjection, bool)> = Vec::new();
        for (vm, proj) in newest
            .view
            .turns
            .iter()
            .zip(newest.page.turns.as_slice().iter())
        {
            if seen.insert(proj.id.as_str()) {
                newest_first.push((vm, proj, true));
            }
        }
        for (page, vm_page) in &self.pages {
            for (vm, proj) in vm_page.turns.iter().zip(page.turns.as_slice().iter()) {
                if seen.insert(proj.id.as_str()) {
                    newest_first.push((vm, proj, false));
                }
            }
        }
        newest_first.reverse();
        newest_first
    }

    /// Schedules a next-frame scroll-offset adjustment after older turns have been laid out,
    /// keeping the previously visible turn pinned in place instead of jumping to the top.
    pub(super) fn flush_scroll_restore(
        &mut self,
        scroll_handle: &gpui::ScrollHandle,
        window: &mut Window,
    ) {
        let Some((prev_max_y, prev_offset_y)) = self.pending_scroll_restore.take() else {
            return;
        };
        let handle = scroll_handle.clone();
        window.on_next_frame(move |_, _| {
            let new_max_y = f32::from(handle.max_offset().y).abs();
            let delta = (new_max_y - prev_max_y).max(0.0);
            if delta > 0.5 {
                let cur = handle.offset();
                let next_y = (prev_offset_y - delta).clamp(-new_max_y, 0.0);
                handle.set_offset(gpui::point(cur.x, px(next_y)));
            }
        });
    }
}

impl ChatPane {
    pub(super) fn load_earlier_turns(
        &mut self,
        project_id: String,
        chat_id: String,
        cursor: PageCursor,
        cx: &mut Context<Self>,
    ) {
        if self.earlier_turns.loading || self.earlier_turns.pages.len() >= MAX_EARLIER_TURN_PAGES {
            return;
        }
        self.earlier_turns.loading = true;
        let runtime = self.state.read(cx).runtime.clone();
        let expected_chat_id = chat_id.clone();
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
                    let next_cursor =
                        if pane.earlier_turns.pages.len() + 1 >= MAX_EARLIER_TURN_PAGES {
                            None
                        } else {
                            page.next_cursor.clone()
                        };
                    pane.earlier_turns.has_loaded_any = true;
                    pane.earlier_turns.next_cursor = next_cursor;
                    if !page.turns.as_slice().is_empty() {
                        pane.follow_bottom.pause();
                        pane.earlier_turns.pages.push((page, vm));
                        pane.earlier_turns.revision = pane.earlier_turns.revision.wrapping_add(1);
                        pane.earlier_turns.pending_scroll_restore =
                            Some((prev_max_y, prev_offset_y));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

pub(super) fn render_load_earlier_turns_row(
    slot_tag: &str,
    loading: bool,
    project_id: String,
    chat_id: String,
    cursor: Option<PageCursor>,
    pane: &Entity<ChatPane>,
    palette: &SagePalette,
) -> AnyElement {
    let click_pane = pane.clone();
    let hover = palette.row_hover;
    let label = if loading {
        "Loading earlier turns…"
    } else {
        "Load earlier turns"
    };
    let icon = if loading {
        IconName::LoaderCircle
    } else {
        IconName::ChevronUp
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
                .child(
                    Icon::new(icon)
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
/// across all loaded chronological turns with zero per-frame base64 decoding or rehashing.
pub(super) fn resolve_chronological_turn_media(
    pane_ref: &mut ChatPane,
    chat_id: Option<&str>,
    active_pid: Option<&str>,
    cx: &mut Context<ChatPane>,
) -> ResolvedTurnMedia {
    type TurnAttachmentSources = Vec<Vec<(String, String, String)>>;
    let (viewed_images, att_sources): (Vec<Vec<_>>, TurnAttachmentSources) = {
        let s = pane_ref.state.read(cx);
        match chat_id.and_then(|id| s.chat_pages.get(id)) {
            Some(chat) => pane_ref
                .earlier_turns
                .chronological_turns(chat)
                .into_iter()
                .map(|(vm, proj, _)| {
                    let imgs = collect_turn_images(
                        proj.items.as_slice(),
                        vm.attachment_item_ids.as_slice(),
                    );
                    let atts = vm
                        .attachment_item_ids
                        .iter()
                        .filter_map(|aid| {
                            let item = proj.items.as_slice().iter().find(|it| &it.id == aid)?;
                            let ItemContent::Image { data_url, .. } = &item.content else {
                                return None;
                            };
                            Some((
                                aid.as_str().to_owned(),
                                format!("att-img-{}", aid.as_str()),
                                data_url.as_str().to_owned(),
                            ))
                        })
                        .collect();
                    (imgs, atts)
                })
                .unzip(),
            None => (Vec::new(), Vec::new()),
        }
    };
    type TurnAttachmentImages = Vec<Vec<Option<Arc<Image>>>>;
    type TurnAttachmentNames = Vec<Vec<Option<String>>>;
    let resolved_images: TurnAttachmentImages = viewed_images
        .iter()
        .map(|imgs| {
            imgs.iter()
                .map(|img_item| resolve_cached_image(pane_ref, img_item, active_pid, cx))
                .collect()
        })
        .collect();
    let (attachments, attachment_names): (TurnAttachmentImages, TurnAttachmentNames) = att_sources
        .iter()
        .map(|atts| {
            atts.iter()
                .enumerate()
                .map(|(idx, (aid, key, url))| {
                    let decoded = resolve_cached_data_url(pane_ref, key, url);
                    let name = pane_ref.attachment_name_cache.resolve_or_insert(
                        aid,
                        idx,
                        url.len(),
                        || match decoded.as_ref() {
                            Some(img) => lookup_attached_image_name(img.bytes()),
                            None => lookup_attached_image_name_for_data_url(url),
                        },
                    );
                    (decoded, name)
                })
                .unzip()
        })
        .unzip();
    ResolvedTurnMedia {
        viewed_images,
        resolved_images,
        attachments,
        attachment_names,
    }
}
