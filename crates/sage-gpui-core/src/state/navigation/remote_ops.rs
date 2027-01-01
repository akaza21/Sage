//! Serialized latest-wins remote project switch and folder open queue.
//!
//! Ensures rapid remote folder/project clicks send the next RPC only after the
//! in-flight RPC finishes (skipping intermediates) and drop stale UI answers.

use gpui::Context;
use sage_domain::project::BootstrapSnapshot;
use sage_host_protocol::id::{HostId, RemotePath};
use sage_host_protocol::route::HostConnectionState;
use sage_repo_state::RefreshReason;

use crate::state::{ArchivedUndo, WorkbenchState};

pub(in crate::state) enum PendingRemoteProjectOp {
    OpenFolder {
        remote_folder: RemotePath,
        display: String,
        from_surface: bool,
        new_thread: bool,
    },
    SwitchProject {
        pid: String,
        preferred_chat_id: Option<String>,
    },
}

#[derive(Default)]
pub(in crate::state) struct RemoteProjectOpQueue {
    in_flight: bool,
    pending: Option<PendingRemoteProjectOp>,
    resync_after_queue: bool,
    missed_project: Option<String>,
}

enum QueueStep {
    DispatchedNext,
    Idle { want_resync: bool },
}

impl WorkbenchState {
    pub(in crate::state) fn has_remote_project_op_in_flight(&self, host_id: HostId) -> bool {
        self.async_refresh
            .remote_project_ops
            .get(&host_id)
            .is_some_and(|q| q.in_flight || q.pending.is_some())
    }

    pub(in crate::state) fn request_resync_after_remote_project_ops(&mut self, host_id: HostId) {
        self.async_refresh
            .remote_project_ops
            .entry(host_id)
            .or_default()
            .resync_after_queue = true;
    }

    pub(in crate::state) fn spawn_remote_open_folder(
        &mut self,
        host_id: HostId,
        remote_folder: RemotePath,
        display: String,
        from_surface: bool,
        new_thread: bool,
        cx: &mut Context<Self>,
    ) {
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        self.enqueue_remote_project_op(
            host_id,
            PendingRemoteProjectOp::OpenFolder {
                remote_folder,
                display,
                from_surface,
                new_thread,
            },
            cx,
        );
    }

    pub(in crate::state) fn spawn_remote_switch_project(
        &mut self,
        host_id: HostId,
        pid: String,
        preferred_chat_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.project_switch_gen = self.project_switch_gen.wrapping_add(1);
        self.enqueue_remote_project_op(
            host_id,
            PendingRemoteProjectOp::SwitchProject {
                pid,
                preferred_chat_id,
            },
            cx,
        );
    }

    /// Keeps the project that was opened while the computer could not be asked for it.
    pub(in crate::state) fn keep_missed_project(
        &self,
        host_id: HostId,
        snap: &mut BootstrapSnapshot,
    ) -> Option<String> {
        let queue = self.async_refresh.remote_project_ops.get(&host_id)?;
        let missed = queue.missed_project.as_ref()?;
        let shown = if self.active_host_id() == host_id {
            self.active_project.as_ref()
        } else {
            self.hosts.workspaces.get(&host_id)?.active_project.as_ref()
        };
        let shown = shown.filter(|project| project.id == *missed)?;
        let mut listed = snap.projects.iter().chain(&snap.unscoped_chats);
        if !listed.any(|project| project.id == *missed) {
            return None;
        }
        snap.project = Some(shown.clone());
        (snap.active_tab_id, snap.session_id) = (None, None);
        (snap.selected_harness_id, snap.selected_model_id) = (None, None);
        Some(missed.clone())
    }

    fn enqueue_remote_project_op(
        &mut self,
        host_id: HostId,
        op: PendingRemoteProjectOp,
        cx: &mut Context<Self>,
    ) {
        let queue = self
            .async_refresh
            .remote_project_ops
            .entry(host_id)
            .or_default();
        queue.missed_project = None;
        if queue.in_flight {
            queue.pending = Some(op);
            return;
        }
        queue.in_flight = true;
        self.dispatch_remote_project_op(host_id, op, cx);
    }

    fn dispatch_remote_project_op(
        &mut self,
        host_id: HostId,
        op: PendingRemoteProjectOp,
        cx: &mut Context<Self>,
    ) {
        let rt = self.runtime.clone();
        let asked_to_connect = &self.hosts.asked_to_connect;
        let connecting_answers =
            matches!(host_id, HostId::Remote(iid) if asked_to_connect.contains(&iid.to_string()));
        cx.spawn(async move |this, cx| match op {
            PendingRemoteProjectOp::OpenFolder {
                remote_folder,
                display,
                from_surface,
                new_thread,
            } => {
                let res = rt.create_project_on_host(host_id, remote_folder).await;
                let _ = this.update(cx, |s, cx| {
                    let QueueStep::Idle { want_resync } =
                        s.advance_remote_project_queue(host_id, cx)
                    else {
                        return;
                    };
                    if s.active_host_id() != host_id {
                        if let Ok(snap) = res {
                            s.store_background_bootstrap_snapshot(host_id, snap);
                            s.ensure_thread_list(cx);
                        }
                        if want_resync && let HostId::Remote(iid) = host_id {
                            s.spawn_remote_resync(iid, cx);
                        }
                        cx.notify();
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            let new_pid = snap.project.as_ref().map(|p| p.id.clone());
                            s.apply_bootstrap_snapshot(snap, None);
                            if from_surface {
                                s.choose_new_thread_project(new_pid.as_deref(), cx);
                            } else if let Some(pid) = &new_pid {
                                s.refresh_repo_state(pid, RefreshReason::ProjectActivated);
                            }
                            s.push_toast(format!("Opened {display}"), false);
                            if new_thread && let Some(pid) = &new_pid {
                                s.create_chat_in_project(pid, cx);
                            }
                        }
                        Err(err) => s.push_toast(format!("Could not open the folder: {err}"), true),
                    }
                    if want_resync && let HostId::Remote(iid) = host_id {
                        s.spawn_remote_resync(iid, cx);
                    }
                    cx.notify();
                });
            }
            PendingRemoteProjectOp::SwitchProject {
                pid,
                preferred_chat_id,
            } => {
                let res = rt.switch_project_on_host(host_id, &pid).await;
                let _ = this.update(cx, |s, cx| {
                    let QueueStep::Idle { want_resync } =
                        s.advance_remote_project_queue(host_id, cx)
                    else {
                        return;
                    };
                    if res.is_err() && !s.is_host_connected(&host_id) {
                        let queue = s.async_refresh.remote_project_ops.entry(host_id);
                        queue.or_default().missed_project = Some(pid.clone());
                    }
                    if s.active_host_id() != host_id {
                        if let Ok(snap) = res {
                            s.store_background_bootstrap_snapshot(host_id, snap);
                            s.ensure_thread_list(cx);
                        }
                        if want_resync && let HostId::Remote(iid) = host_id {
                            s.spawn_remote_resync(iid, cx);
                        }
                        cx.notify();
                        return;
                    }
                    match res {
                        Ok(snap) => {
                            s.apply_bootstrap_snapshot(snap, preferred_chat_id);
                            s.flush_pending_chat_loads(cx);
                            if !s.is_active_project_private() {
                                s.refresh_repo_state(&pid, RefreshReason::ProjectActivated);
                            }
                        }
                        Err(_) if !s.is_host_connected(&host_id) => {
                            let state = s.host_connection_state(&host_id);
                            if !connecting_answers
                                && !state.is_some_and(HostConnectionState::is_connecting)
                            {
                                let words = s.not_connected_words(&host_id);
                                s.push_toast(words, true);
                            }
                        }
                        Err(err) => {
                            s.push_toast(format!("Could not open the project: {err}"), true)
                        }
                    }
                    if want_resync && let HostId::Remote(iid) = host_id {
                        s.spawn_remote_resync(iid, cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn advance_remote_project_queue(
        &mut self,
        host_id: HostId,
        cx: &mut Context<Self>,
    ) -> QueueStep {
        let mut want_resync = false;
        let next = self
            .async_refresh
            .remote_project_ops
            .get_mut(&host_id)
            .and_then(|q| {
                let pending = q.pending.take();
                if pending.is_none() {
                    q.in_flight = false;
                    want_resync = std::mem::replace(&mut q.resync_after_queue, false);
                }
                pending
            });
        if let Some(op) = next {
            self.dispatch_remote_project_op(host_id, op, cx);
            QueueStep::DispatchedNext
        } else {
            QueueStep::Idle { want_resync }
        }
    }

    pub(in crate::state) fn spawn_remote_restore_archived(
        &self,
        undo: ArchivedUndo,
        cx: &mut Context<Self>,
    ) {
        let rt = self.runtime.clone();
        let host_id = undo.host_id;
        cx.spawn(async move |this, cx| {
            let res = rt
                .restore_chat_on_host(host_id, &undo.project_id, &undo.chat_id)
                .await;
            let _ = this.update(cx, |s, cx| {
                match res {
                    Ok(()) => {
                        s.reread_threads(host_id, cx);
                        s.push_toast(format!("Restored {}", undo.title), false);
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
}
