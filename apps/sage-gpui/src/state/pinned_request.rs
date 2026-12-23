use gpui::{Context, SharedString, Task};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::load_first_and_latest_prompt;

use super::WorkbenchState;
use super::citation_format::sanitize_single_line_bounded;
use crate::runtime::BackendRuntime;

const MAX_PINNED_REQUESTS: usize = 64;
const MAX_REQUEST_BYTES: usize = 1_024;

pub(super) struct PinnedRequest {
    text: Option<SharedString>,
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
            self.load_pinned_request(chat_id, cx);
        }
        cx.notify();
    }

    pub(super) fn load_pinned_request(&mut self, chat_id: &str, cx: &mut Context<Self>) {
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
        let pinned = PinnedRequest { text, _load: load };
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
    let [first, _] = load_first_and_latest_prompt(runtime.database(), &project, &chat)
        .map_err(|error| error.to_string())?;
    Ok(first
        .map(|text| sanitize_single_line_bounded(&text, MAX_REQUEST_BYTES))
        .filter(|text| !text.is_empty()))
}
