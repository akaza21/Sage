//! Shared backend actions and formatting helpers for the Agent left sidebar.

use gpui::{App, Context, Entity};
use sage_core::time::now_millis;
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::{ChatReadMark, CleanupScope, DataCleanupStore as _, mark_read};

use crate::state::{ArchivedUndo, WorkbenchState};

use super::AgentSidebar;

impl AgentSidebar {
    pub(super) fn sync_from_state(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<Self>,
    ) {
        let (
            in_agent,
            rev,
            pinned_rev,
            git_rev,
            show_branches,
            proj_id,
            overlay,
            rail_tab,
            cid,
            done_ids,
        ) = {
            let s = state.read(cx);
            (
                s.window_mode == WorkbenchWindowMode::Agent,
                s.rail_revision,
                s.pinned_apps_rev,
                s.git_revision,
                s.sidebar_inbox_prefs().3,
                s.active_project.as_ref().map(|p| p.id.clone()),
                s.overlay,
                s.sidebar_rail_tab,
                s.active_chat_id.clone(),
                s.done_chat_ids.clone(),
            )
        };
        let tab_changed = rail_tab != self.last_rail_tab;
        let done_changed = done_ids != self.last_done_ids;
        let rev_changed = rev != self.last_rail_revision;
        let transient_reset = overlay != self.last_overlay
            || tab_changed
            || cid != self.last_active_cid
            || done_changed
            || rev_changed;
        self.last_overlay = overlay;
        self.last_rail_tab = rail_tab;
        self.last_active_cid = cid;
        self.last_done_ids = done_ids;
        if !in_agent {
            if self.was_agent_mode {
                self.clear_transient(cx);
            } else {
                self.inbox_buckets.reset();
            }
            self.was_agent_mode = false;
            return;
        }
        let became_visible = !self.was_agent_mode;
        if tab_changed || became_visible {
            self.inbox_buckets.reset();
        }
        if transient_reset {
            self.clear_hover_state();
            if overlay.is_some() {
                self.open_popover = None;
            }
        }
        self.was_agent_mode = true;
        let needs_branch_probe = show_branches
            && state.read(cx).projects.iter().any(|p| {
                proj_id.as_deref() != Some(p.id.as_str())
                    && !self.project_branches.contains_key(&p.id)
            });
        let needs_refresh = rev != self.last_rail_revision
            || pinned_rev != self.last_pinned_apps_rev
            || git_rev != self.last_git_revision
            || proj_id != self.last_pinned_project_id
            || needs_branch_probe
            || (became_visible && self.rail_statuses.is_empty());
        if needs_refresh {
            self.refresh_chat_statuses(cx);
        }
        cx.notify();
    }
}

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
            s.create_projectless_new_chat(cx);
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

pub(crate) fn archive_chat_with_undo(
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
            s.clear_project_split_if_contains(pid, cid);
            s.prune_chat_from_history(cid);
            s.clear_review_if_chat(cid);
            s.purge_chat_ephemeral_state(cid, cx);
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

pub(super) fn delete_archived_chat_confirmed(
    state: &Entity<WorkbenchState>,
    pid: &str,
    cid: &str,
    cx: &mut App,
) {
    let runtime = state.read(cx).runtime.clone();
    let project_id = pid.to_owned();
    let chat_id = cid.to_owned();
    let st = state.clone();
    cx.spawn(async move |cx| {
        let del_pid = project_id.clone();
        let del_cid = chat_id.clone();
        let result = cx
            .background_executor()
            .spawn(async move { runtime.delete_archived_chat(&del_pid, &del_cid) })
            .await;
        cx.update(|cx| {
            st.update(cx, |s, cx| {
                match result {
                    Ok(()) => {
                        s.purge_chat_ephemeral_state(&chat_id, cx);
                        s.prune_chat_from_history(&chat_id);
                        s.clear_review_if_chat(&chat_id);
                        if s.undo_archive
                            .as_ref()
                            .is_some_and(|u| u.chat_id == chat_id)
                        {
                            s.undo_archive = None;
                        }
                        s.reload_bootstrap();
                        s.push_toast("Chat deleted permanently", false);
                    }
                    Err(err) => s.push_toast(format!("Delete failed: {err}"), true),
                }
                cx.notify();
            });
        });
    })
    .detach();
}

pub(super) fn remove_project_with_cleanup(
    state: &Entity<WorkbenchState>,
    pid: &str,
    name: &str,
    cx: &mut App,
) {
    state.update(cx, |s, cx| {
        if s.unsaved_files_in(pid) > 0 {
            s.push_toast(
                format!("{name} has unsaved files. Save or close them first."),
                true,
            );
            cx.notify();
            return;
        }
        let chat_ids: Vec<String> = s
            .projects
            .iter()
            .find(|p| p.id == pid)
            .map(|p| {
                p.rail_chats
                    .iter()
                    .map(|c| c.id.clone())
                    .chain(p.rail_archived.iter().map(|c| c.id.clone()))
                    .collect()
            })
            .unwrap_or_default();
        match s.runtime.database().clean_up(pid, CleanupScope::Project) {
            Ok(out) => {
                if let Some(reason) = out.refusal {
                    s.push_toast(format!("Remove incomplete: {reason}"), true);
                } else {
                    for cid in &chat_ids {
                        s.purge_chat_ephemeral_state(cid, cx);
                        s.prune_chat_from_history(cid);
                        s.clear_review_if_chat(cid);
                    }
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
        if let Err(err) = s.runtime.settings().mark_chat_unread(cid) {
            s.push_toast(format!("Mark unread failed: {err}"), true);
        }
        cx.notify();
    });
}
