use gpui::{App, AppContext as _, Entity};
use sage_domain::chat::WorkbenchWindowMode;
use sage_host_protocol::id::HostId;

use crate::state::{ArchivedUndo, WorkbenchState};

pub(crate) fn format_relative_age(updated_at: Option<i64>, now_ms: i64) -> String {
    let Some(ts) = updated_at else {
        return String::new();
    };
    let secs = (now_ms - ts).max(0) / 1000;
    if secs < 90 {
        "now".into()
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else if secs < 86_400 * 14 {
        format!("{}d", secs / 86_400)
    } else {
        format!("{}w", secs / (86_400 * 7))
    }
}

pub(crate) fn create_chat_in_project(
    state: &Entity<WorkbenchState>,
    project_id: Option<String>,
    cx: &mut App,
) {
    state.update(cx, |s, cx| match project_id {
        Some(pid) => {
            s.create_chat_in_project(&pid, cx);
        }
        None => {
            s.create_projectless_new_chat(cx);
        }
    });
}

pub(crate) fn open_chat_to_side_in_project(
    state: &Entity<WorkbenchState>,
    pid: &str,
    cid: &str,
    cx: &mut App,
) {
    state.update(cx, |s, cx| {
        if s.open_chat_to_side_in_project(pid, cid.to_owned(), cx) {
            s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        }
    });
}

pub(crate) fn toggle_pin_chat(state: &Entity<WorkbenchState>, pid: &str, cid: &str, cx: &mut App) {
    state.update(cx, |s, cx| {
        let host_id = s.host_id_for_chat(cid);
        if host_id.is_remote() {
            return s.toggle_remote_pin(host_id, pid, cid, cx);
        }
        match s.runtime.toggle_pin_for_host(host_id, pid, cid) {
            Ok(()) => {
                s.flip_listed_pin(cid);
                s.reload_bootstrap();
            }
            Err(err) => s.push_toast(
                format!("Could not pin the thread: {}", err.public_message()),
                true,
            ),
        }
        cx.notify();
    });
}

pub(crate) fn archive_chat_with_undo(
    state: &Entity<WorkbenchState>,
    pid: &str,
    cid: &str,
    title: &str,
    cx: &mut App,
) {
    let undo = ArchivedUndo {
        host_id: state.read(cx).host_id_for_chat(cid),
        project_id: pid.to_owned(),
        chat_id: cid.to_owned(),
        title: title.to_owned(),
    };
    let runtime = state.read(cx).runtime.clone();
    let state = state.clone();
    cx.spawn(async move |cx| {
        let (host_id, project_id, chat_id) =
            (undo.host_id, undo.project_id.clone(), undo.chat_id.clone());
        let archived = cx
            .background_spawn(async move {
                runtime
                    .archive_chat_on_host(host_id, &project_id, &chat_id)
                    .await
            })
            .await;
        state.update(cx, |s, cx| {
            match archived {
                Err(err) => {
                    s.push_toast(
                        format!("Could not archive the thread: {}", err.public_message()),
                        true,
                    );
                }
                Ok(archived) => {
                    for chat_id in &archived {
                        if s.active_chat_id.as_ref() == Some(chat_id) {
                            s.active_chat_id = None;
                        }
                        s.clear_project_split_if_contains(&undo.project_id, chat_id);
                        s.prune_chat_from_history(chat_id);
                        s.clear_review_if_chat(chat_id);
                        s.cancel_dictation_for_chat(chat_id, cx);
                    }
                    s.undo_archive = Some(undo);
                    s.reread_threads(host_id, cx);
                }
            }
            cx.notify();
        });
    })
    .detach();
}

pub(crate) fn archived_place(project: &str, other_chats: usize) -> String {
    match other_chats {
        0 => project.to_owned(),
        others => format!("{project} · {} chats", others + 1),
    }
}

pub(crate) fn confirm_delete_label(other_chats: usize) -> String {
    match other_chats {
        0 => "Confirm delete".to_owned(),
        others => format!("Delete {} chats", others + 1),
    }
}

pub(crate) fn deleted_message(chats: usize) -> String {
    match chats {
        1 => "Chat deleted permanently".to_owned(),
        chats => format!("{chats} chats deleted permanently"),
    }
}

pub(crate) fn restore_archived_chat(
    state: &Entity<WorkbenchState>,
    host_id: HostId,
    pid: &str,
    cid: &str,
    cx: &mut App,
) {
    let runtime = state.read(cx).runtime.clone();
    let (state, project_id, chat_id) = (state.clone(), pid.to_owned(), cid.to_owned());
    cx.spawn(async move |cx| {
        let id = chat_id.clone();
        let restored = cx
            .background_spawn(async move {
                runtime
                    .restore_chat_on_host(host_id, &project_id, &id)
                    .await
            })
            .await;
        state.update(cx, |s, cx| {
            match restored {
                Ok(()) => {
                    s.undo_archive.take_if(|undo| undo.chat_id == chat_id);
                    s.reread_threads(host_id, cx);
                    s.push_toast("Chat restored", false);
                }
                Err(err) => s.push_toast(
                    format!("Could not restore the thread: {}", err.public_message()),
                    true,
                ),
            }
            cx.notify();
        });
    })
    .detach();
}

pub(crate) fn delete_archived_chat_confirmed(
    state: &Entity<WorkbenchState>,
    host_id: HostId,
    pid: &str,
    cid: &str,
    cx: &mut App,
) {
    let runtime = state.read(cx).runtime.clone();
    let (project_id, chat_id) = (pid.to_owned(), cid.to_owned());
    let st = state.clone();
    cx.spawn(async move |cx| {
        let result =
            cx.background_executor()
                .spawn(async move {
                    runtime.delete_archived_chat_for_host(host_id, &project_id, &chat_id)
                })
                .await;
        cx.update(|cx| {
            st.update(cx, |s, cx| {
                match result {
                    Ok(deleted) => {
                        s.forget_deleted_chats(host_id, &deleted, cx);
                        s.push_toast(deleted_message(deleted.len()), false);
                    }
                    Err(err) => {
                        s.reread_threads(host_id, cx);
                        s.push_toast(
                            format!("Could not delete the thread: {}", err.public_message()),
                            true,
                        );
                    }
                }
                cx.notify();
            });
        });
    })
    .detach();
}

pub(crate) fn remove_project_with_cleanup(
    state: &Entity<WorkbenchState>,
    pid: &str,
    name: &str,
    cx: &mut App,
) {
    state.update(cx, |s, cx| {
        if let Some(file) = s.unsaved_file_in_a_tab(pid) {
            return s.refuse_to_remove(name, &file, cx);
        }
        let (runtime, host_id) = (s.runtime.clone(), s.runtime.host_for_project(pid));
        let (project_id, name) = (pid.to_owned(), name.to_owned());
        cx.spawn(async move |state, cx| {
            let removing = project_id.clone();
            let removed = cx.background_executor().spawn(async move {
                let kept = runtime.unsaved_editor_files(host_id, vec![removing.clone()])?;
                if let Some(file) = kept.into_values().flatten().last() {
                    return Ok(Err(file));
                }
                runtime.remove_project(&removing).map(Ok)
            });
            let removed = match removed.await {
                Ok(Err(file)) => {
                    let _ = state.update(cx, |s, cx| s.refuse_to_remove(&name, &file, cx));
                    return;
                }
                Ok(Ok(removed)) => Ok(removed),
                Err(error) => Err(error),
            };
            let _ = state.update(cx, |s, cx| {
                s.forget_removed_project(&project_id, &name, removed, cx);
            });
        })
        .detach();
    });
}

pub(crate) fn mark_chat_unread_action(state: &Entity<WorkbenchState>, cid: &str, cx: &mut App) {
    state.update(cx, |s, cx| {
        s.mark_chat_unread(cid, cx);
    });
}
