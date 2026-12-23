use gpui::{App, Entity};
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::{CleanupScope, DataCleanupStore as _};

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
        match s.runtime.toggle_pin_chat(pid, cid) {
            Ok(()) => {
                s.flip_listed_pin(cid);
                s.reload_bootstrap();
            }
            Err(err) => s.push_toast(format!("Pin failed: {err}"), true),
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
    state.update(cx, |s, cx| {
        match s.runtime.archive_chat(pid, cid) {
            Err(err) => s.push_toast(format!("Archive failed: {err}"), true),
            Ok(archived) => {
                for chat_id in &archived {
                    if s.active_chat_id.as_ref() == Some(chat_id) {
                        s.active_chat_id = None;
                    }
                    s.clear_project_split_if_contains(pid, chat_id);
                    s.prune_chat_from_history(chat_id);
                    s.clear_review_if_chat(chat_id);
                    s.cancel_dictation_for_chat(chat_id, cx);
                }
                s.undo_archive = Some(ArchivedUndo {
                    project_id: pid.to_owned(),
                    chat_id: cid.to_owned(),
                    title: title.to_owned(),
                });
                s.reload_bootstrap();
            }
        }
        cx.notify();
    });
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
    pid: &str,
    cid: &str,
    cx: &mut App,
) {
    state.update(cx, |s, cx| {
        match s.runtime.restore_chat(pid, cid) {
            Ok(()) => {
                if s.undo_archive.as_ref().is_some_and(|u| u.chat_id == cid) {
                    s.undo_archive = None;
                }
                s.reload_bootstrap();
                s.push_toast("Chat restored", false);
            }
            Err(err) => s.push_toast(format!("Restore failed: {err}"), true),
        }
        cx.notify();
    });
}

pub(crate) fn delete_archived_chat_confirmed(
    state: &Entity<WorkbenchState>,
    pid: &str,
    cid: &str,
    cx: &mut App,
) {
    let runtime = state.read(cx).runtime.clone();
    let (project_id, chat_id) = (pid.to_owned(), cid.to_owned());
    let st = state.clone();
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move { runtime.delete_archived_chat(&project_id, &chat_id) })
            .await;
        cx.update(|cx| {
            st.update(cx, |s, cx| {
                match result {
                    Ok(deleted) => {
                        s.forget_deleted_chats(&deleted, cx);
                        s.push_toast(deleted_message(deleted.len()), false);
                    }
                    Err(err) => {
                        s.reload_bootstrap();
                        s.push_toast(format!("Delete failed: {err}"), true);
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
        match s.unsaved_file_in(pid) {
            Ok(None) => {}
            Ok(Some(file)) => {
                s.push_toast(
                    format!(
                        "{name} has unsaved changes in {}. Save or close that file first.",
                        file.relative_path
                    ),
                    true,
                );
                cx.notify();
                return;
            }
            Err(err) => {
                s.push_toast(format!("Remove failed: {err}"), true);
                cx.notify();
                return;
            }
        }
        match s.runtime.database().clean_up(pid, CleanupScope::Project) {
            Ok(out) => {
                s.forget_deleted_chats(&out.deleted, cx);
                if let Some(reason) = out.refusal {
                    s.push_toast(format!("Remove incomplete: {reason}"), true);
                } else {
                    s.prune_project_editor_state(pid);
                    let _ = s.runtime.settings().clear_agent_chat_split(pid);
                    if s.undo_archive.as_ref().is_some_and(|u| u.project_id == pid) {
                        s.undo_archive = None;
                    }
                    if s.active_project.as_ref().map(|p| p.id.as_str()) == Some(pid) {
                        s.active_chat_id = None;
                        s.split_chats = None;
                    }
                    s.reload_bootstrap();
                    s.push_toast(format!("Removed {name}"), false);
                }
            }
            Err(err) => s.push_toast(format!("Remove failed: {err}"), true),
        }
        cx.notify();
    });
}

pub(crate) fn mark_chat_unread_action(state: &Entity<WorkbenchState>, cid: &str, cx: &mut App) {
    state.update(cx, |s, cx| {
        s.mark_chat_unread(cid, cx);
    });
}
