//! Cloning a Git repository: the folder it goes to, its progress and how it ends.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, AppContext as _, Context, Entity};
use sage_core::error::{AppError, AppResult};
use tokio::sync::watch;

use super::pick_folder;
use crate::state::{MessageAction, WorkbenchState};

pub fn prompt_clone_folder(
    state: Entity<WorkbenchState>,
    address: String,
    name: String,
    cx: &mut App,
) {
    let prompt = "Choose the folder to clone into";
    pick_folder(state, prompt, cx, move |state, parent, cx| {
        state.clone_into(address, name, parent, cx);
    });
}

impl WorkbenchState {
    fn clone_into(
        &mut self,
        address: String,
        name: String,
        parent: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let title = format!("Cloning Git repository “{name}”…");
        let toast = self.push_progress_toast(title.clone(), cx);
        let cancelled = Arc::new(AtomicBool::new(false));
        self.set_message_action(toast, MessageAction::Cancel(Arc::clone(&cancelled)));
        let (shown, mut progress) = watch::channel(String::new());
        let (runtime, cancel) = (self.runtime.clone(), Arc::clone(&cancelled));
        cx.spawn(async move |this, cx| {
            let clone = cx.background_spawn(async move {
                runtime.clone_repository(&address, &parent, cancel, move |line| {
                    shown.send_replace(line.trim_start_matches("remote: ").to_owned());
                })
            });
            while progress.changed().await.is_ok() {
                let line = progress.borrow_and_update().clone();
                let _ = this.update(cx, |state, cx| {
                    state.show_progress(toast, format!("{title}\n{line}"), cx);
                });
            }
            let cloned = clone.await;
            let was_cancelled = cancelled.load(Ordering::Acquire);
            let _ = this.update(cx, |state, cx| {
                state.end_clone(toast, &name, cloned, was_cancelled, cx);
            });
        })
        .detach();
    }

    fn end_clone(
        &mut self,
        toast: u64,
        name: &str,
        cloned: AppResult<PathBuf>,
        was_cancelled: bool,
        cx: &mut Context<Self>,
    ) {
        match cloned {
            Ok(folder) => {
                let ask = format!("“{name}” is cloned. Would you like to open it?");
                let toast = self.finish_progress_toast(toast, ask, false, cx);
                self.set_message_action(toast, MessageAction::OpenFolder(folder));
            }
            Err(error) => {
                let error = match error {
                    AppError::InvalidRequest(why) => why,
                    error => error.to_string(),
                };
                let message = if was_cancelled {
                    error
                } else {
                    format!("“{name}” could not be cloned: {error}")
                };
                self.finish_progress_toast(toast, message, !was_cancelled, cx);
            }
        }
    }
}
