//! Async GPUI state actions for native chat Fork (`H1`), Rewind (`H1`), and Retry-in-place (`O4`).

use gpui::Context;

use super::WorkbenchState;

impl WorkbenchState {
    /// Forks `chat_id` from `turn_id` on a background thread, then refreshes and selects the child chat.
    pub fn fork_chat_from_turn(
        &mut self,
        chat_id: String,
        turn_id: String,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.strict_project_id_for_chat(&chat_id) else {
            self.push_toast("Cannot fork: chat project not found.", true);
            cx.notify();
            return;
        };
        let rt = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { rt.fork_chat_from_turn(&project_id, &chat_id, &turn_id) })
                .await;
            let _ = this.update(cx, |s, cx| {
                match res {
                    Ok(child_id) => {
                        s.reload_bootstrap_selecting(Some(child_id));
                        s.push_toast("Forked chat", false);
                    }
                    Err(err) => s.push_toast(err.public_message().to_owned(), true),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Rewinds `chat_id` before `turn_id` (optionally restoring files and/or resending `resend_prompt`
    /// in place for `O4` Retry).
    pub fn rewind_chat_to_turn(
        &mut self,
        chat_id: String,
        session_id: String,
        turn_id: String,
        restore_files: bool,
        resend_prompt: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.strict_project_id_for_chat(&chat_id) else {
            self.push_toast("Cannot rewind: chat project not found.", true);
            cx.notify();
            return;
        };
        let rt = self.runtime.clone();
        let pid_bg = project_id.clone();
        let cid_bg = chat_id.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    rt.rewind_chat_to_turn(&pid_bg, &cid_bg, &session_id, &turn_id, restore_files)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                match res {
                    Ok(summary) => {
                        s.reload_chat_page(&project_id, &chat_id);
                        if let Some(prompt) = resend_prompt {
                            let _ = s.dispatch_prompt_to_chat(Some(chat_id), prompt, false, cx);
                        } else {
                            let msg = summary.unwrap_or_else(|| {
                                if restore_files {
                                    "Rewound conversation and restored files".to_owned()
                                } else {
                                    "Rewound conversation".to_owned()
                                }
                            });
                            s.push_toast(msg, false);
                        }
                    }
                    Err(err) => s.push_toast(err.public_message().to_owned(), true),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
