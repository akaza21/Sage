//! Cloning a Git repository: the folder it goes to, its progress and how it ends.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, AppContext as _, Context, Entity};
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::id::{HostId, RemotePath};
use tokio::sync::watch;

use super::pick_folder;
use crate::state::{MessageAction, RemoteFolderPickerPurpose, WorkbenchState};

pub fn prompt_clone_folder(
    state: Entity<WorkbenchState>,
    address: String,
    name: String,
    cx: &mut App,
) {
    if state.read(cx).active_host_id().is_remote() {
        state.update(cx, |s, cx| {
            s.open_remote_folder_picker(
                RemoteFolderPickerPurpose::CloneRepository { address, name },
                cx,
            );
        });
        return;
    }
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
                self.set_message_action(toast, MessageAction::OpenFolder(HostId::Local, folder));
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

    pub fn clone_into_remote(
        &mut self,
        host_id: HostId,
        address: String,
        name: String,
        parent: RemotePath,
        cx: &mut Context<Self>,
    ) {
        let host_name = self.host_display_name(&host_id);
        let title = format!("Cloning Git repository “{name}” on {host_name}…");
        let toast = self.push_progress_toast(title.clone(), cx);
        let cancelled = Arc::new(AtomicBool::new(false));
        self.set_message_action(toast, MessageAction::Cancel(Arc::clone(&cancelled)));
        let clone_id = uuid::Uuid::new_v4().to_string();
        self.hosts
            .remote_clone_toasts
            .insert(clone_id.clone(), (toast, title));
        let runtime = self.runtime.clone();
        let cancel_rt = runtime.clone();
        let cancel_id = clone_id.clone();
        let cancel_flag = Arc::clone(&cancelled);
        let done_flag = Arc::new(AtomicBool::new(false));
        let done_watch = Arc::clone(&done_flag);
        cx.spawn(async move |_, cx| {
            while !done_watch.load(Ordering::Acquire) {
                if cancel_flag.load(Ordering::Acquire) {
                    let _ = cancel_rt.cancel_clone_on_host(host_id, cancel_id).await;
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let cloned = runtime
                .clone_repository_on_host(host_id, &address, parent, Some(clone_id.clone()))
                .await;
            done_flag.store(true, Ordering::Release);
            let was_cancelled = cancelled.load(Ordering::Acquire);
            let _ = this.update(cx, |state, cx| {
                state.hosts.remote_clone_toasts.remove(&clone_id);
                match cloned {
                    Ok(folder) => {
                        let ask = format!(
                            "“{name}” is cloned on {host_name}. Would you like to open it?"
                        );
                        let toast = state.finish_progress_toast(toast, ask, false, cx);
                        state.set_message_action(
                            toast,
                            MessageAction::OpenFolder(host_id, PathBuf::from(folder.as_str())),
                        );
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
                        state.finish_progress_toast(toast, message, !was_cancelled, cx);
                    }
                }
            });
        })
        .detach();
    }
}
