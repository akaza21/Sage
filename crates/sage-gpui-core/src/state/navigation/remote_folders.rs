//! Remote folder picker orchestration and add-folder-to-project flows (`RC 5062632714`).

use gpui::{App, Context, Entity};
use sage_host_protocol::id::{HostId, RemotePath};
use sage_repo_state::RefreshReason;

use super::pick_folder;
use crate::state::{
    ActiveOverlay, RemoteFolderPickerPurpose, RemoteFolderPickerRequest, WorkbenchState,
    WorkbenchWindowMode,
};

/// Opens a folder picker (remote browser modal when viewing a remote computer, native dialog when local).
pub fn prompt_open_project_folder(state: Entity<WorkbenchState>, cx: &mut App) {
    if state.read(cx).active_host_id().is_remote() {
        state.update(cx, |s, cx| {
            s.open_remote_folder_picker(RemoteFolderPickerPurpose::OpenProject, cx);
        });
        return;
    }
    pick_folder(state, "Open project folder", cx, |state, folder, cx| {
        state.open_new_folder_async(folder, cx);
    });
}

/// Adds a second folder to the active project (remote picker on remote hosts, native dialog locally).
pub fn prompt_add_project_root(state: Entity<WorkbenchState>, cx: &mut App) {
    let (host_id, project_id) = {
        let s = state.read(cx);
        let pid = s
            .active_project
            .as_ref()
            .filter(|p| !p.is_internal)
            .map(|p| p.id.clone());
        (s.active_host_id(), pid)
    };
    let Some(project_id) = project_id else {
        state.update(cx, |s, cx| {
            s.push_toast(
                "Open a project folder first before adding another folder.",
                true,
            );
            cx.notify();
        });
        return;
    };
    if host_id.is_remote() {
        state.update(cx, |s, cx| {
            s.open_remote_folder_picker(
                RemoteFolderPickerPurpose::AddProjectRoot { project_id },
                cx,
            );
        });
        return;
    }
    pick_folder(
        state,
        "Add folder to project",
        cx,
        move |state, folder, cx| {
            match state.runtime.add_project_root(&project_id, &folder) {
                Ok(_) => {
                    state.reload_bootstrap();
                    state.refresh_repo_state(&project_id, RefreshReason::ProjectActivated);
                    state.push_toast(format!("Added {}", folder.display()), false);
                }
                Err(err) => state.push_toast(format!("Could not add the folder: {err}"), true),
            }
            cx.notify();
        },
    );
}

impl WorkbenchState {
    pub fn open_remote_folder_picker(
        &mut self,
        purpose: RemoteFolderPickerPurpose,
        cx: &mut Context<Self>,
    ) {
        self.hosts.remote_folder_picker = Some(RemoteFolderPickerRequest {
            host_id: self.active_host_id(),
            purpose,
        });
        self.overlay = Some(ActiveOverlay::RemoteFolderPicker);
        cx.notify();
    }

    pub fn open_remote_folder_path(
        &mut self,
        host_id: HostId,
        remote_folder: RemotePath,
        new_thread: bool,
        cx: &mut Context<Self>,
    ) {
        if self.active_host_id() != host_id {
            self.switch_host(host_id, cx);
        }
        let from_surface = self.window_mode == WorkbenchWindowMode::Surface;
        let display = remote_folder.as_str().to_owned();
        self.spawn_remote_open_folder(
            host_id,
            remote_folder,
            display,
            from_surface,
            new_thread,
            cx,
        );
    }

    pub fn add_remote_project_root(
        &mut self,
        host_id: HostId,
        project_id: String,
        remote_folder: RemotePath,
        cx: &mut Context<Self>,
    ) {
        let rt = self.runtime.clone();
        let display = remote_folder.as_str().to_owned();
        cx.spawn(async move |this, cx| {
            let res = rt
                .add_project_root_on_host(host_id, &project_id, remote_folder)
                .await;
            let _ = this.update(cx, |s, cx| {
                match res {
                    Ok(summary) => {
                        if s.active_host_id() == host_id {
                            if s.active_project
                                .as_ref()
                                .is_some_and(|p| p.id == summary.id)
                            {
                                s.active_project = Some(summary);
                            }
                            if let HostId::Remote(iid) = host_id {
                                s.spawn_remote_resync(iid, cx);
                            }
                            s.refresh_repo_state(&project_id, RefreshReason::ProjectActivated);
                        }
                        s.push_toast(format!("Added {display}"), false);
                    }
                    Err(err) => s.push_toast(format!("Could not add the folder: {err}"), true),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
