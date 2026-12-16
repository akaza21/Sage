//! Overview dismissal, Goal mutation, Git repo refresh, Image/Diagram Lightbox,
//! and referenced-thread return pill helpers on `WorkbenchState`.

use std::collections::HashSet;

use gpui::Context;
use sage_acp_service::pull_requests::parse_github_pr_url;
use sage_workbench_store::ChatPullRequest;

use super::{ImageLightboxState, LightboxImageItem, ReferencedThreadReturn, WorkbenchState};

const MAX_IN_FLIGHT_PR_URLS: usize = 128;

/// Extracts canonical GitHub PR URLs (`https://github.com/owner/repo/pull/N`) mentioned in `page`
/// that are not already persisted in `existing` or currently being resolved in `in_flight`.
pub fn extract_pending_github_pr_urls(
    page: &sage_acp_store::AcpChatPage,
    existing: Option<&[ChatPullRequest]>,
    in_flight: &HashSet<String>,
) -> Vec<String> {
    let mut urls: Vec<String> = Vec::new();
    for turn in page.turns.as_slice() {
        for item in turn.items.as_slice() {
            let text = match &item.content {
                sage_acp_store::ItemContent::Text { text, .. }
                | sage_acp_store::ItemContent::UserPrompt { text } => text.as_str(),
                _ => continue,
            };
            for token in text.split_whitespace() {
                let clean = token.trim_matches(|c: char| "()[]<>\"'.,;".contains(c));
                if !clean.contains("/pull/") {
                    continue;
                }
                let Some(pr_ref) = parse_github_pr_url(clean) else {
                    continue;
                };
                if !urls.iter().any(|u| u == &pr_ref.url)
                    && !in_flight.contains(&pr_ref.url)
                    && !existing.is_some_and(|list| list.iter().any(|p| p.url == pr_ref.url))
                {
                    urls.push(pr_ref.url);
                    if urls.len() >= 8 {
                        return urls;
                    }
                }
            }
        }
    }
    urls
}

impl WorkbenchState {
    pub(crate) fn is_git_auto_refreshing(&self) -> bool {
        self.async_refresh.git_refresh_task.is_some()
    }

    pub(super) fn clear_in_flight_pr_urls(&mut self, chat_id: &str, synced_urls: &[String]) {
        if let Some(set) = self.in_flight_pr_urls.get_mut(chat_id) {
            for url in synced_urls {
                set.remove(url);
            }
            if set.is_empty() {
                self.in_flight_pr_urls.remove(chat_id);
            }
        }
    }

    pub(crate) fn has_in_flight_prs_for_chat(&self, chat_id: Option<&str>) -> bool {
        chat_id.is_some_and(|cid| {
            self.in_flight_pr_urls
                .get(cid)
                .is_some_and(|s| !s.is_empty())
        })
    }

    pub fn refresh_active_repositories_if_needed(&mut self, cx: &mut Context<Self>) {
        if !self.is_active_project_private()
            && self.repositories.roots.is_empty()
            && let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone())
        {
            self.refresh_active_repositories_async(pid, cx);
        }
    }

    pub(crate) fn refresh_active_repositories_async(
        &mut self,
        project_id: String,
        cx: &mut Context<Self>,
    ) {
        self.async_refresh.git_refresh_gen = self.async_refresh.git_refresh_gen.wrapping_add(1);
        let refresh_gen = self.async_refresh.git_refresh_gen;
        let rt = self.runtime.clone();
        let pid = project_id.clone();
        self.async_refresh.git_refresh_task = Some(cx.spawn(async move |this, cx| {
            let status = cx
                .background_executor()
                .spawn(async move { rt.git_status(&pid).ok() })
                .await;
            let _ = this.update(cx, |s, cx| {
                if s.async_refresh.git_refresh_gen != refresh_gen {
                    return;
                }
                s.async_refresh.git_refresh_task = None;
                if let Some(status) = status
                    && s.active_project
                        .as_ref()
                        .is_some_and(|p| p.id == project_id)
                {
                    s.repositories = status;
                    s.git_revision = s.git_revision.wrapping_add(1);
                    cx.notify();
                }
            });
        }));
    }

    /// Closes the Overview popover when dismissed by the user.
    pub fn dismiss_overview_for_active_turn(&mut self, cx: &mut Context<Self>) {
        self.overlay = None;
        cx.notify();
    }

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
        spec: crate::mermaid::LightboxRasterSpec,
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
                    crate::mermaid::rasterize_diagram_for_lightbox_view(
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
                                    key,
                                    my_gen,
                                    entry.render_image,
                                    (entry.width, entry.height),
                                    entry.crop,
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
        key: crate::state::LightboxHiResKey,
        gen_id: u64,
        image: std::sync::Arc<gpui::RenderImage>,
        intrinsic: (f32, f32),
        crop: Option<(f32, f32, f32, f32)>,
        cx: &mut Context<Self>,
    ) {
        let Some(lb) = &mut self.lightbox else {
            crate::editor::image_tab::drop_render_image(image, cx);
            return;
        };
        let cur = lb.active_index % lb.images.len().max(1);
        let matches_active = lb.hi_res_gen == gen_id
            && cur == key.0
            && lb
                .images
                .get(cur)
                .and_then(|item| item.diagram_source.as_ref().map(|(s, _)| s.as_str()))
                == Some(key.1.as_str());
        if !matches_active {
            crate::editor::image_tab::drop_render_image(image, cx);
            return;
        }
        if let Some(old) = lb.hi_res_diagram.replace(super::LightboxHiResDiagram {
            key,
            image,
            width: intrinsic.0,
            height: intrinsic.1,
            crop,
        }) {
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
        self.overlay = None;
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

    /// Refreshes cached PRs for all visible rail chats (fast local SQLite lookup).
    pub fn refresh_chat_pull_requests_cache(&mut self) {
        self.chat_pull_requests.clear();
        for container in self.projects.iter().chain(self.unscoped_chats.iter()) {
            for chat in &container.rail_chats {
                let prs = self.runtime.chat_pull_requests(&chat.id);
                if !prs.is_empty() {
                    self.chat_pull_requests.insert(chat.id.clone(), prs);
                }
            }
        }
    }

    /// Scans a loaded chat's turns for newly mentioned GitHub PR URLs and resolves them off-thread.
    pub(super) fn scan_chat_pull_requests(
        &mut self,
        chat_id: &str,
        page: &sage_acp_store::AcpChatPage,
    ) {
        let empty = HashSet::new();
        let existing_in_flight = self.in_flight_pr_urls.get(chat_id).unwrap_or(&empty);
        let urls = extract_pending_github_pr_urls(
            page,
            self.chat_pull_requests.get(chat_id).map(Vec::as_slice),
            existing_in_flight,
        );
        if urls.is_empty() {
            return;
        }
        let total: usize = self.in_flight_pr_urls.values().map(HashSet::len).sum();
        if total >= MAX_IN_FLIGHT_PR_URLS {
            self.in_flight_pr_urls.clear();
        }
        let entry = self
            .in_flight_pr_urls
            .entry(chat_id.to_owned())
            .or_default();
        for url in &urls {
            entry.insert(url.clone());
        }
        self.runtime
            .sync_chat_pull_requests_async(chat_id.to_owned(), urls);
    }
}
