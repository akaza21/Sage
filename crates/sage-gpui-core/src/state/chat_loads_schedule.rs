use std::time::{Duration, Instant};

use gpui::Context;

use super::super::WorkbenchState;

const CHAT_PAGE_REFRESH_MIN_INTERVAL: Duration = Duration::from_millis(50);

impl WorkbenchState {
    pub(in crate::state) fn finish_remote_page_read(
        &mut self,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        let refresh = &mut self.async_refresh;
        if let Some(reads) = refresh.remote_page_reads.get_mut(chat_id) {
            *reads -= 1;
            if *reads > 0 {
                return;
            }
            refresh.remote_page_reads.remove(chat_id);
        }
        refresh
            .last_chat_page_refresh
            .insert(chat_id.to_owned(), Instant::now());
        if let Some(project_id) = refresh.pending_chat_page_reloads.remove(chat_id) {
            self.schedule_visible_chat_reload(project_id, chat_id.to_owned(), cx);
        }
    }

    pub(in crate::state) fn reload_visible_chat_from_projection(
        &mut self,
        project_id: &str,
        chat_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.reload_chat_page_inner(project_id, chat_id, true, cx);
    }

    pub(in crate::state) fn schedule_visible_chat_reload(
        &mut self,
        project_id: String,
        chat_id: String,
        cx: &mut Context<Self>,
    ) {
        let ar = &mut self.async_refresh;
        if ar.remote_page_reads.contains_key(&chat_id) {
            ar.pending_chat_page_reloads.insert(chat_id, project_id);
            return;
        }
        let elapsed = ar
            .last_chat_page_refresh
            .get(&chat_id)
            .map(Instant::elapsed)
            .unwrap_or(CHAT_PAGE_REFRESH_MIN_INTERVAL);
        if elapsed >= CHAT_PAGE_REFRESH_MIN_INTERVAL
            || self.pending_send_turns.contains_key(&chat_id)
        {
            ar.pending_chat_page_reloads.remove(&chat_id);
            self.reload_visible_chat_from_projection(&project_id, &chat_id, cx);
            return;
        }
        ar.pending_chat_page_reloads.insert(chat_id, project_id);
        if ar.chat_page_reload_task.is_none() {
            let wait = CHAT_PAGE_REFRESH_MIN_INTERVAL.saturating_sub(elapsed);
            ar.chat_page_reload_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |s, cx| {
                    s.async_refresh.chat_page_reload_task = None;
                    let pending: Vec<_> =
                        s.async_refresh.pending_chat_page_reloads.drain().collect();
                    let active_pid = s.active_project.as_ref().map(|p| p.id.clone());
                    let visible = s.visible_chat_ids();
                    for (cid, pid) in pending {
                        if active_pid.as_deref() == Some(pid.as_str())
                            && visible.iter().any(|v| v == &cid)
                        {
                            s.reload_visible_chat_from_projection(&pid, &cid, cx);
                        }
                    }
                });
            }));
        }
    }
}
