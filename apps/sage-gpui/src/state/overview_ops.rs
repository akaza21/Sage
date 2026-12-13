//! Overview auto-surface, Goal mutation, Git repo refresh, Image/Diagram Lightbox,
//! and referenced-thread return pill helpers on `WorkbenchState`.

use gpui::Context;

use super::{
    ActiveOverlay, ImageLightboxState, LightboxImageItem, ReferencedThreadReturn, WorkbenchState,
};

impl WorkbenchState {
    pub fn refresh_active_repositories_if_needed(&self, cx: &mut Context<Self>) {
        if !self.is_active_project_private()
            && self.repositories.roots.is_empty()
            && let Some(pid) = self.active_project.as_ref().map(|p| p.id.clone())
        {
            self.refresh_active_repositories_async(pid, cx);
        }
    }

    pub(super) fn refresh_active_repositories_async(
        &self,
        project_id: String,
        cx: &mut Context<Self>,
    ) {
        let rt = self.runtime.clone();
        let pid = project_id.clone();
        cx.spawn(async move |this, cx| {
            let status = cx
                .background_executor()
                .spawn(async move { rt.git_status(&pid).ok() })
                .await;
            if let Some(status) = status {
                let _ = this.update(cx, |s, cx| {
                    if s.active_project
                        .as_ref()
                        .is_some_and(|p| p.id == project_id)
                    {
                        s.repositories = status;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    /// Closes Overview and remembers the currently running turn so auto-open never fights
    /// an explicit user dismissal during that turn.
    pub fn dismiss_overview_for_active_turn(&mut self, cx: &mut Context<Self>) {
        self.overlay = None;
        if let Some(tid) = self
            .active_chat_id
            .as_deref()
            .and_then(|cid| self.chat_pages.get(cid))
            .and_then(|l| l.view.cancellable_turn_id.as_ref())
        {
            self.overview_dismissed_turn_id = Some(tid.as_str().to_owned());
        }
        cx.notify();
    }

    /// Auto-surfaces Overview when a live turn produces fresh Plan/Tasks or Goal updates,
    /// staying closed by default when idle or explicitly dismissed by the user for that turn.
    pub(super) fn maybe_auto_open_overview(&mut self, chat_id: &str) {
        let Some(loaded) = self.chat_pages.get(chat_id) else {
            return;
        };
        let Some(turn_id) = loaded.view.cancellable_turn_id.as_ref() else {
            return;
        };
        if self.overview_dismissed_turn_id.as_deref() == Some(turn_id.as_str()) {
            return;
        }
        let mut sig = 0u64;
        if let Some(turn) = loaded
            .page
            .turns
            .as_slice()
            .iter()
            .find(|t| t.id == *turn_id)
        {
            for item in turn.items.as_slice() {
                match &item.content {
                    sage_acp_store::ItemContent::Plan { entries }
                        if !entries.as_slice().is_empty() =>
                    {
                        sig = sig.wrapping_add(
                            item.revision.get().wrapping_mul(31) + entries.as_slice().len() as u64,
                        );
                    }
                    sage_acp_store::ItemContent::UserPrompt { text }
                    | sage_acp_store::ItemContent::Text {
                        role: sage_acp_store::TextRole::User,
                        text,
                    } if text.as_str().trim_start().starts_with("/goal ") => {
                        sig = sig.wrapping_add(text.as_str().len() as u64 + 500);
                    }
                    _ => {}
                }
            }
        }
        if let sage_acp_core::GoalState::Goal { snapshot } = &loaded.page.goal {
            sig = sig.wrapping_add(snapshot.objective.len() as u64 + 1_000);
        }
        if sig == 0 {
            return;
        }
        let key = (turn_id.as_str().to_owned(), sig);
        if self.overview_auto_sig.as_ref() != Some(&key) {
            self.overview_auto_sig = Some(key);
            if self.overlay.is_none() {
                self.overlay = Some(ActiveOverlay::Overview);
            }
        }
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
        let idx = active_index.min(images.len() - 1);
        self.lightbox = Some(ImageLightboxState {
            images,
            active_index: idx,
        });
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
            cx.notify();
        }
    }

    pub fn close_lightbox(&mut self, cx: &mut Context<Self>) {
        if self.lightbox.take().is_some() {
            cx.notify();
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
}
