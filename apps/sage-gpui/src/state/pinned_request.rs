use gpui::{Context, SharedString, Task};
use sage_acp_protocol::contract::{SageChatId, SageProjectId, SageTurnId};
use sage_acp_store::load_first_and_latest_prompts;

use super::WorkbenchState;
use super::citation_format::sanitize_single_line_bounded;
use super::new_thread::without_carried_summary;
use crate::runtime::BackendRuntime;

const MAX_PINNED_REQUESTS: usize = 64;
const MAX_REQUEST_BYTES: usize = 1_024;

pub(super) struct PinnedRequest {
    text: Option<SharedString>,
    newest_turn: Option<SageTurnId>,
    _load: Task<()>,
}

impl WorkbenchState {
    pub fn is_request_pinned(&self, chat_id: &str) -> bool {
        self.pinned_requests.contains_key(chat_id)
    }

    pub fn pinned_request(&self, chat_id: &str) -> Option<SharedString> {
        self.pinned_requests.get(chat_id)?.text.clone()
    }

    pub fn toggle_pinned_request(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.pinned_requests.remove(chat_id).is_none() {
            self.load_pinned_request(chat_id, true, cx);
        }
        cx.notify();
    }

    pub fn reload_pinned_request(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        if self.is_request_pinned(chat_id) {
            self.load_pinned_request(chat_id, false, cx);
        }
    }

    pub(super) fn fill_empty_pinned_request(&mut self, chat_id: &str, cx: &mut Context<Self>) {
        let newest_turn = self.newest_turn(chat_id);
        if (self.pinned_requests.get(chat_id))
            .is_some_and(|pin| pin.text.is_none() && pin.newest_turn != newest_turn)
        {
            self.load_pinned_request(chat_id, false, cx);
        }
    }

    fn newest_turn(&self, chat_id: &str) -> Option<SageTurnId> {
        let page = &self.chat_pages.get(chat_id)?.page;
        Some(page.turns.as_slice().first()?.id.clone())
    }

    fn load_pinned_request(&mut self, chat_id: &str, pressed: bool, cx: &mut Context<Self>) {
        let Some(project_id) = self.strict_project_id_for_chat(chat_id) else {
            self.push_toast("This chat could not be found.", true);
            return;
        };
        if self.pinned_requests.len() >= MAX_PINNED_REQUESTS {
            let shown = self.visible_chat_ids();
            let mut pinned = self.pinned_requests.keys();
            if let Some(hidden) = pinned.find(|id| !shown.contains(id)).cloned() {
                self.pinned_requests.remove(&hidden);
            }
        }
        let runtime = self.runtime.clone();
        let chat = chat_id.to_owned();
        let load = cx.spawn(async move |this, cx| {
            let (chat, loaded) = cx
                .background_executor()
                .spawn(async move {
                    let loaded = first_request(&runtime, &project_id, &chat);
                    (chat, loaded)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                match loaded {
                    Ok(Some(text)) => {
                        if let Some(pinned) = s.pinned_requests.get_mut(&chat) {
                            pinned.text = Some(text.into());
                        }
                    }
                    Ok(None) if !pressed => {
                        if let Some(pinned) = s.pinned_requests.get_mut(&chat) {
                            pinned.text = None;
                        }
                        s.fill_empty_pinned_request(&chat, cx);
                    }
                    Ok(None) => {
                        s.pinned_requests.remove(&chat);
                        s.push_toast("This chat has no request to pin yet.", false);
                    }
                    Err(error) => {
                        s.pinned_requests.remove(&chat);
                        s.push_toast(format!("The request could not be pinned: {error}"), true);
                    }
                }
                cx.notify();
            });
        });
        let text = self.pinned_request(chat_id);
        let pinned = PinnedRequest {
            text,
            newest_turn: self.newest_turn(chat_id),
            _load: load,
        };
        self.pinned_requests.insert(chat_id.to_owned(), pinned);
    }
}

fn first_request(
    runtime: &BackendRuntime,
    project_id: &str,
    chat_id: &str,
) -> Result<Option<String>, String> {
    let project = SageProjectId::parse(project_id).map_err(|error| error.to_string())?;
    let chat = SageChatId::parse(chat_id).map_err(|error| error.to_string())?;
    let (first, _) = load_first_and_latest_prompts(runtime.database(), &project, &chat)
        .map_err(|error| error.to_string())?;
    Ok(first
        .map(|text| {
            let written = without_carried_summary(&text).trim();
            let mut shown = sanitize_single_line_bounded(written, MAX_REQUEST_BYTES);
            if written.len() > MAX_REQUEST_BYTES {
                shown.push('…');
            }
            shown
        })
        .filter(|text| !text.is_empty()))
}
