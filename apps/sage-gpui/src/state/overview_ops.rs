//! Overview dismissal, Goal mutation, Image/Diagram Lightbox,
//! and referenced-thread return pill helpers on `WorkbenchState`.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use gpui::{App, AppContext as _, Context};
use sage_host_protocol::rpc::WireGoalChange;

use super::{
    ImageLightboxState, LightboxHiResDiagram, LightboxHiResKey, LightboxImageItem,
    ReferencedThreadReturn, WorkbenchState,
};
use crate::editor::image_tab::drop_render_image;
use crate::mermaid::{
    LIGHTBOX_STAGE_ID, LightboxRasterRequest, ViewportRasterSpec, release_viewport_raster,
    request_lightbox_viewport_raster,
};

impl ImageLightboxState {
    fn forget_drawing(&mut self, cx: &mut App) {
        self.hi_res_gen_live.fetch_add(1, Ordering::AcqRel);
        release_viewport_raster(LIGHTBOX_STAGE_ID, cx);
        if let Some(old) = self.hi_res_diagram.take() {
            drop_render_image(old.diagram.render_image, cx);
        }
    }
}

impl WorkbenchState {
    /// Triggers a native session Goal mutation (`Pause` / `Clear`) for the active chat.
    pub fn mutate_active_goal(&mut self, change: WireGoalChange, cx: &mut Context<Self>) {
        let target = self.active_chat_id.as_deref().and_then(|cid| {
            let loaded = self.chat_pages.get(cid)?;
            let sid = loaded.page.current_session_id.as_ref()?;
            Some((
                loaded.view.project_id.as_str().to_owned(),
                cid.to_owned(),
                sid.as_str().to_owned(),
            ))
        });
        let Some((pid, cid, sid)) = target else {
            return;
        };
        let runtime = self.runtime.clone();
        let changed =
            cx.background_spawn(async move { runtime.change_goal(pid, cid, sid, change) });
        cx.spawn(async move |this, cx| {
            if let Err(error) = changed.await {
                let _ = this.update(cx, |state, cx| {
                    state.push_toast(error.public_message(), true);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Opens the Image / Diagram Lightbox overlay at `active_index`.
    pub fn open_lightbox(
        &mut self,
        images: Vec<LightboxImageItem>,
        active_index: usize,
        cx: &mut Context<Self>,
    ) {
        if images.is_empty() {
            return;
        }
        if let Some(prev) = &mut self.lightbox {
            prev.forget_drawing(cx);
        }
        let idx = active_index.min(images.len() - 1);
        self.lightbox = Some(ImageLightboxState {
            images,
            active_index: idx,
            hi_res_diagram: None,
            hi_res_gen_live: Arc::default(),
        });
        cx.notify();
    }

    pub fn request_lightbox_hi_res(
        &mut self,
        key: LightboxHiResKey,
        spec: ViewportRasterSpec,
        waits: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(lb) = &self.lightbox else { return };
        let Some((source, _)) = lb.images.get(key.0).and_then(|i| i.diagram_source.clone()) else {
            return;
        };
        let expected_gen = lb.hi_res_gen_live.fetch_add(1, Ordering::AcqRel) + 1;
        let expected_index = key.0;
        let weak = cx.entity().downgrade();
        let sync_hit = request_lightbox_viewport_raster(
            LightboxRasterRequest {
                stage_id: LIGHTBOX_STAGE_ID,
                src: &source,
                id: key.1,
                viewport_key: key.2,
                spec,
                waits,
            },
            move |diagram, cx| {
                let shows = LightboxHiResDiagram { key, diagram };
                let Some(entity) = weak.upgrade() else {
                    drop_render_image(shows.diagram.render_image, cx);
                    return;
                };
                entity.update(cx, |s, cx| {
                    let valid = s.lightbox.as_ref().is_some_and(|lb| {
                        lb.active_index == expected_index
                            && lb.hi_res_gen_live.load(Ordering::Acquire) == expected_gen
                    });
                    if valid {
                        s.set_lightbox_hi_res(shows, cx);
                    } else {
                        drop_render_image(shows.diagram.render_image, cx);
                    }
                });
            },
            cx,
        );
        if let Some(diagram) = sync_hit {
            self.set_lightbox_hi_res(LightboxHiResDiagram { key, diagram }, cx);
        }
    }

    pub fn set_lightbox_hi_res(&mut self, drawn: LightboxHiResDiagram, cx: &mut Context<Self>) {
        if let Some(lb) = &mut self.lightbox {
            let incoming = Arc::clone(&drawn.diagram.render_image);
            if let Some(old) = lb.hi_res_diagram.replace(drawn)
                && !Arc::ptr_eq(&old.diagram.render_image, &incoming)
            {
                drop_render_image(old.diagram.render_image, cx);
            }
            cx.notify();
        } else {
            drop_render_image(drawn.diagram.render_image, cx);
        }
    }

    pub fn step_lightbox(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(lb) = &self.lightbox
            && !lb.images.is_empty()
        {
            let len = lb.images.len();
            let by = if delta >= 0 { 1 } else { len - 1 };
            self.show_lightbox_image((lb.active_index + by) % len, cx);
        }
    }

    pub fn show_lightbox_image(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(lb) = &mut self.lightbox
            && lb.active_index != index
        {
            lb.active_index = index;
            lb.forget_drawing(cx);
            cx.notify();
        }
    }

    pub fn close_lightbox(&mut self, cx: &mut Context<Self>) -> bool {
        crate::popover::PopoverDismissRegistry::unregister("image-lightbox", cx);
        if let Some(mut prev) = self.lightbox.take() {
            prev.forget_drawing(cx);
            if crate::mermaid::viewport_raster_pool_bytes() == 0 {
                crate::mermaid::clear_parsed_svg_cache();
            }
            cx.notify();
            true
        } else {
            false
        }
    }

    /// Jumps to a referenced thread while saving a return pill back to the originating chat.
    pub fn jump_to_referenced_thread(
        &mut self,
        target_project_id: &str,
        target_chat_id: String,
        cx: &mut Context<Self>,
    ) {
        if let (Some(cur_proj), Some(cur_chat)) = (
            self.active_project.as_ref().map(|p| p.id.clone()),
            self.active_chat_id.clone(),
        ) && cur_chat != target_chat_id
        {
            let title = self
                .all_chat_containers()
                .flat_map(|p| p.rail_chats.iter())
                .find(|c| c.id == cur_chat)
                .map(|c| crate::shell::display_chat_title(&c.title))
                .unwrap_or_else(|| "Previous thread".to_owned());
            self.return_thread = Some(ReferencedThreadReturn {
                project_id: cur_proj,
                chat_id: cur_chat,
                target_chat_id: target_chat_id.clone(),
                title,
            });
        }
        self.select_chat_in_project(target_project_id, target_chat_id, cx);
    }

    pub fn return_to_origin_thread(&mut self, cx: &mut Context<Self>) {
        if let Some(origin) = self.return_thread.take() {
            if let Some(split) = &self.split_chats
                && (split.primary_chat_id == origin.target_chat_id
                    || split.secondary_chat_id == origin.target_chat_id)
            {
                self.active_chat_id = Some(origin.target_chat_id);
            }
            self.select_chat_in_project(&origin.project_id, origin.chat_id, cx);
        }
    }

    /// Focuses `chat_id` first when clicked from a non-active split pane, then opens the right-pane
    /// Artifacts lens focused on `focus` so `sync_right_pane_tabs` never clobbers it (`A3`).
    pub fn open_chat_artifact_in_right_pane(
        &mut self,
        chat_id: Option<&str>,
        focus: Option<super::PendingArtifactFocus>,
        cx: &mut Context<Self>,
    ) {
        if let Some(cid) = chat_id
            && self.active_chat_id.as_deref() != Some(cid)
        {
            self.focus_visible_chat(cid.to_owned(), cx);
            self.sync_overview_db_artifacts_async(cx);
        }
        self.open_artifact_in_right_pane(focus, cx);
    }

    /// Stores a captured HTML artifact q90 JPEG frame in the bounded LRU cache and decodes its
    /// `112x72` inline-card miniature off the UI thread, freeing GPU textures if evicted early.
    pub fn store_html_thumb(
        &mut self,
        key: crate::mermaid::viewers::html_thumb_cache::HtmlThumbKey,
        jpeg: std::sync::Arc<[u8]>,
        size: (u32, u32),
        cx: &mut Context<Self>,
    ) {
        if !self
            .html_thumb_cache
            .insert(key.clone(), std::sync::Arc::clone(&jpeg), size, cx)
            || self.html_thumb_cache.has_card_thumb(&key)
        {
            return;
        }
        let svg = cx.svg_renderer();
        cx.spawn(async move |this, cx| {
            let thumb = cx
                .background_executor()
                .spawn(async move {
                    crate::mermaid::viewers::html_thumb_cache::decode_card_thumb(&jpeg, svg)
                })
                .await;
            if let Some(thumb) = thumb {
                cx.update(|cx| {
                    if let Some(ent) = this.upgrade() {
                        ent.update(cx, |s, cx| {
                            s.html_thumb_cache.set_card_thumb(&key, thumb, cx);
                            cx.notify();
                        });
                    } else {
                        crate::editor::image_tab::drop_render_image(thumb, cx);
                    }
                });
            }
        })
        .detach();
    }
}
