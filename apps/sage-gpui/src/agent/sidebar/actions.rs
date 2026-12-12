//! Shared backend actions and formatting helpers for the Agent left sidebar.

use gpui::{App, Entity};
use sage_core::time::now_millis;
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::{ChatReadMark, CleanupScope, DataCleanupStore as _, mark_read};

use crate::state::{ArchivedUndo, WorkbenchState};

pub(super) fn format_relative_age(updated_at: Option<i64>, now_ms: i64) -> String {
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

pub(super) fn create_chat_in_project(
    state: &Entity<WorkbenchState>,
    project_id: Option<String>,
    cx: &mut App,
) {
    state.update(cx, |s, cx| match project_id {
        Some(pid) => {
            s.create_chat_in_project(&pid, cx);
        }
        None => {
            s.create_chat_in_active_project(cx);
        }
    });
}

pub(super) fn select_chat_in_project(
    state: &Entity<WorkbenchState>,
    pid: &str,
    cid: String,
    cx: &mut App,
) {
    state.update(cx, |s, cx| {
        if !s.select_chat_in_project(pid, cid.clone(), cx) {
            return;
        }
        let mark = ChatReadMark {
            chat_id: cid,
            read_through: now_millis(),
        };
        if let Err(err) = mark_read(s.runtime.database(), s.runtime.settings(), &mark) {
            s.push_toast(format!("Mark read failed: {err}"), true);
            cx.notify();
        }
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
    });
}

pub(super) fn open_chat_to_side_in_project(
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

pub(super) fn toggle_pin_chat(state: &Entity<WorkbenchState>, pid: &str, cid: &str, cx: &mut App) {
    state.update(cx, |s, cx| {
        match s.runtime.toggle_pin_chat(pid, cid) {
            Ok(()) => s.reload_bootstrap(),
            Err(err) => s.push_toast(format!("Pin failed: {err}"), true),
        }
        cx.notify();
    });
}

pub(super) fn archive_chat_with_undo(
    state: &Entity<WorkbenchState>,
    pid: &str,
    cid: &str,
    title: &str,
    cx: &mut App,
) {
    state.update(cx, |s, cx| {
        if let Err(err) = s.runtime.archive_chat(pid, cid) {
            s.push_toast(format!("Archive failed: {err}"), true);
        } else {
            if s.active_chat_id.as_deref() == Some(cid) {
                s.active_chat_id = None;
            }
            s.close_split_slot(cid, cx);
            s.purge_chat_ephemeral_state(cid);
            s.undo_archive = Some(ArchivedUndo {
                project_id: pid.to_owned(),
                chat_id: cid.to_owned(),
                title: title.to_owned(),
            });
            s.reload_bootstrap();
        }
        cx.notify();
    });
}

pub(super) fn restore_archived_chat(
    state: &Entity<WorkbenchState>,
    pid: &str,
    cid: &str,
    cx: &mut App,
) {
    state.update(cx, |s, cx| {
        match s.runtime.restore_chat(pid, cid) {
            Ok(()) => {
                s.reload_bootstrap();
                s.push_toast("Chat restored", false);
            }
            Err(err) => s.push_toast(format!("Restore failed: {err}"), true),
        }
        cx.notify();
    });
}

pub(super) fn delete_archived_chat_confirmed(
    state: &Entity<WorkbenchState>,
    pid: &str,
    cid: &str,
    cx: &mut App,
) {
    state.update(cx, |s, cx| {
        match s.runtime.delete_archived_chat(pid, cid) {
            Ok(()) => {
                s.purge_chat_ephemeral_state(cid);
                if s.undo_archive.as_ref().is_some_and(|u| u.chat_id == cid) {
                    s.undo_archive = None;
                }
                s.reload_bootstrap();
                s.push_toast("Chat deleted permanently", false);
            }
            Err(err) => s.push_toast(format!("Delete failed: {err}"), true),
        }
        cx.notify();
    });
}

pub(super) fn remove_project_with_cleanup(
    state: &Entity<WorkbenchState>,
    pid: &str,
    name: &str,
    cx: &mut App,
) {
    state.update(cx, |s, cx| {
        match s.runtime.database().clean_up(pid, CleanupScope::Project) {
            Ok(out) => {
                if let Some(reason) = out.refusal {
                    s.push_toast(format!("Remove incomplete: {reason}"), true);
                } else {
                    if s.active_project.as_ref().map(|p| p.id.as_str()) == Some(pid) {
                        s.active_chat_id = None;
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

pub(super) fn mark_all_chats_read(state: &Entity<WorkbenchState>, cx: &mut App) {
    state.update(cx, |s, cx| {
        let now = now_millis();
        let mut first_err: Option<String> = None;
        for project in s.projects.iter().chain(s.unscoped_chats.iter()) {
            for chat in &project.rail_chats {
                let mark = ChatReadMark {
                    chat_id: chat.id.clone(),
                    read_through: now,
                };
                if let Err(err) = mark_read(s.runtime.database(), s.runtime.settings(), &mark)
                    && first_err.is_none()
                {
                    first_err = Some(err.to_string());
                }
            }
        }
        if let Some(err) = first_err {
            s.push_toast(format!("Mark all read failed: {err}"), true);
        } else {
            s.push_toast("Marked all as read", false);
        }
        cx.notify();
    });
}

pub(super) fn mark_chat_unread_action(state: &Entity<WorkbenchState>, cid: &str, cx: &mut App) {
    state.update(cx, |s, cx| {
        if let Err(err) = s.runtime.settings().mark_chat_unread(cid) {
            s.push_toast(format!("Mark unread failed: {err}"), true);
        }
        cx.notify();
    });
}
