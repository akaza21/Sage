//! Overview dismissal, Goal mutation, Image/Diagram Lightbox,
//! and referenced-thread return pill helpers on `WorkbenchState`.

use gpui::Context;

use super::{ImageLightboxState, LightboxImageItem, ReferencedThreadReturn, WorkbenchState};

impl WorkbenchState {
    /// Triggers a native session Goal mutation (`Pause` / `Clear`) for the active chat.
    pub fn mutate_active_goal(
        &mut self,
        action: sage_acp_core::GoalAction,
        cx: &mut Context<Self>,
    ) {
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
        self.runtime.mutate_goal_async(pid, cid, sid, action);
        cx.notify();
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
        if let Some(prev) = self.lightbox.take() {
            prev.hi_res_gen_live
                .store(u64::MAX, std::sync::atomic::Ordering::Release);
            if let Some(old) = prev.hi_res_diagram {
                crate::editor::image_tab::drop_render_image(old.image, cx);
            }
        }
        let idx = active_index.min(images.len() - 1);
        self.lightbox = Some(ImageLightboxState {
            images,
            active_index: idx,
            hi_res_diagram: None,
            hi_res_gen: 0,
            hi_res_gen_live: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
        });
        cx.notify();
    }

    pub fn request_lightbox_hi_res(
        &mut self,
        key: crate::state::LightboxHiResKey,
        is_raw_svg: bool,
        spec: crate::mermaid::ViewportRasterSpec,
        debounce_ms: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(lb) = &mut self.lightbox else {
            return;
        };
        lb.hi_res_gen = lb.hi_res_gen.wrapping_add(1);
        let my_gen = lb.hi_res_gen;
        lb.hi_res_gen_live
            .store(my_gen, std::sync::atomic::Ordering::Release);
        let gen_live = lb.hi_res_gen_live.clone();
        let svg = cx.svg_renderer();
        let (source, dark) = (key.1.clone(), key.2);
        cx.spawn(async move |this, cx| {
            if debounce_ms > 0 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(debounce_ms))
                    .await;
                if gen_live.load(std::sync::atomic::Ordering::Acquire) != my_gen {
                    return;
                }
            }
            let gen_bg = gen_live.clone();
            let rendered = cx
                .background_executor()
                .spawn(async move {
                    if gen_bg.load(std::sync::atomic::Ordering::Acquire) != my_gen {
                        return Ok(None);
                    }
                    crate::mermaid::rasterize_diagram_for_viewport(
                        &source, is_raw_svg, dark, spec, &svg,
                    )
                    .map(Some)
                })
                .await;
            match rendered {
                Ok(Some(entry)) => {
                    cx.update(|cx| {
                        if let Some(ent) = this.upgrade() {
                            ent.update(cx, |s, cx| {
                                s.set_lightbox_hi_res(
                                    super::LightboxHiResDiagram {
                                        key,
                                        image: entry.render_image,
                                        width: entry.width,
                                        height: entry.height,
                                        crop: entry.crop,
                                        text_overlay: entry.text_overlay,
                                        hit_index: entry.hit_index,
                                    },
                                    my_gen,
                                    cx,
                                );
                            });
                        } else {
                            crate::editor::image_tab::drop_render_image(entry.render_image, cx);
                        }
                    });
                }
                Ok(None) => {}
                Err(err) => {
                    tracing::debug!(error = %err, "lightbox diagram raster failed");
                }
            }
        })
        .detach();
    }

    pub fn set_lightbox_hi_res(
        &mut self,
        diagram: super::LightboxHiResDiagram,
        gen_id: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(lb) = &mut self.lightbox else {
            crate::editor::image_tab::drop_render_image(diagram.image, cx);
            return;
        };
        let cur = lb.active_index % lb.images.len().max(1);
        let matches_active = lb.hi_res_gen == gen_id
            && cur == diagram.key.0
            && lb
                .images
                .get(cur)
                .and_then(|item| item.diagram_source.as_ref().map(|(s, _)| s.as_str()))
                == Some(diagram.key.1.as_str());
        if !matches_active {
            crate::editor::image_tab::drop_render_image(diagram.image, cx);
            return;
        }
        if let Some(old) = lb.hi_res_diagram.replace(diagram) {
            crate::editor::image_tab::drop_render_image(old.image, cx);
        }
        cx.notify();
    }

    pub fn step_lightbox(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(lb) = &mut self.lightbox
            && !lb.images.is_empty()
        {
            let len = lb.images.len();
            lb.active_index = if delta >= 0 {
                (lb.active_index + 1) % len
            } else {
                (lb.active_index + len - 1) % len
            };
            lb.hi_res_gen = lb.hi_res_gen.wrapping_add(1);
            lb.hi_res_gen_live
                .store(lb.hi_res_gen, std::sync::atomic::Ordering::Release);
            if let Some(old) = lb.hi_res_diagram.take() {
                crate::editor::image_tab::drop_render_image(old.image, cx);
            }
            cx.notify();
        }
    }

    pub fn close_lightbox(&mut self, cx: &mut Context<Self>) -> bool {
        crate::popover::PopoverDismissRegistry::unregister("image-lightbox", cx);
        if let Some(prev) = self.lightbox.take() {
            prev.hi_res_gen_live
                .store(u64::MAX, std::sync::atomic::Ordering::Release);
            if let Some(old) = prev.hi_res_diagram {
                crate::editor::image_tab::drop_render_image(old.image, cx);
            }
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
    /// Artifacts lens focused on `focus` so `sync_right_pane_tabs_for_chat` never clobbers it (`A3`).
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
