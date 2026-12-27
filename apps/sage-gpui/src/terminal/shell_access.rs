use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_core::text::clip_utf8;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    CTRL_C, INPUT_BYTES, ProjectLeaseGuard, TerminalAuthority, TerminalAuthorityFuture,
    TerminalError, TerminalHandle, TerminalScope,
};
use sage_workspace::Workspace;

use crate::runtime::BackendRuntime;

use super::authority::{HOME_TERMINAL_PROJECT_ID, TerminalProjectAuthority};
use super::remote_pty::toast_write_error;

const INPUT_PAUSE: Duration = Duration::from_millis(20);
const HOME_TERMINAL_ROOT_ID: &str = "sage-home-root";

#[derive(Clone)]
pub(super) struct ShellAccess {
    pub(super) runtime: BackendRuntime,
    pub(super) projects: TerminalProjectAuthority,
    pub(super) scope: TerminalScope,
    pub(super) folder: Option<ResourceRef>,
}

impl ShellAccess {
    fn home(&self) -> PathBuf {
        std::env::home_dir()
            .filter(|home| home.is_dir())
            .unwrap_or_else(|| self.runtime.profile_dir().to_path_buf())
    }

    fn chosen_folder(&self, folder: &ResourceRef) -> Option<PathBuf> {
        let project_id = self.scope.project.as_str();
        self.runtime
            .resolve_resource_path_checked(project_id, folder, true)
            .ok()
            .map(|(path, _)| path)
    }

    pub(super) fn first_folder(&self) -> Option<PathBuf> {
        let project_id = self.scope.project.as_str();
        if let Some(folder) = &self.folder {
            self.chosen_folder(folder)
        } else if project_id == HOME_TERMINAL_PROJECT_ID {
            Some(self.home())
        } else {
            Some(
                self.runtime
                    .primary_workspace(project_id)
                    .ok()?
                    .root()
                    .to_path_buf(),
            )
        }
    }

    fn launch_workspace(&self) -> Option<Workspace> {
        let project_id = self.scope.project.as_str();
        if let Some(folder) = &self.folder {
            return Workspace::open(project_id, &folder.root_id, &self.chosen_folder(folder)?).ok();
        }
        self.runtime
            .primary_workspace(project_id)
            .or_else(|_| Workspace::open(project_id, HOME_TERMINAL_ROOT_ID, &self.home()))
            .ok()
    }

    pub(super) async fn write(
        &self,
        handle: TerminalHandle,
        bytes: &[u8],
        interrupts: &AtomicUsize,
    ) {
        let text = String::from_utf8_lossy(bytes);
        let mut rest = text.as_ref();
        while !rest.is_empty() {
            let (chunk, tail) = rest.split_at(clip_utf8(rest, INPUT_BYTES).len());
            match self
                .runtime
                .engine()
                .terminals()
                .write_input(self, &self.scope, handle, chunk)
                .await
            {
                Ok(()) => rest = tail,
                Err(TerminalError::Busy)
                    if bytes != CTRL_C && interrupts.load(Ordering::Acquire) > 0 =>
                {
                    return;
                }
                Err(TerminalError::Busy) => tokio::time::sleep(INPUT_PAUSE).await,
                Err(TerminalError::Ended | TerminalError::UnknownSession) => return,
                Err(error) => {
                    toast_write_error(&self.runtime, error);
                    return;
                }
            }
        }
    }
}

impl TerminalAuthority for ShellAccess {
    fn lock_project<'a>(
        &'a self,
        project: &'a SageProjectId,
        generation: ProjectGeneration,
    ) -> TerminalAuthorityFuture<'a, ProjectLeaseGuard<'a>> {
        Box::pin(async move {
            self.projects
                .authorize_host(HostId::Local, project, generation)?;
            Ok(Box::new(()) as ProjectLeaseGuard<'a>)
        })
    }

    fn resolve_launch_root<'a>(
        &'a self,
        scope: &'a TerminalScope,
    ) -> TerminalAuthorityFuture<'a, (ProjectLeaseGuard<'a>, ProjectRootAuthority)> {
        Box::pin(async move {
            let (project, generation) = (scope.project.clone(), scope.generation);
            let lease = self.lock_project(&scope.project, generation).await?;
            let root = self.launch_workspace().and_then(|workspace| {
                let root_id = SageRootId::parse(workspace.root_id()).ok()?;
                ProjectRootAuthority::acquire(workspace, project, generation, root_id).ok()
            });
            Ok((lease, root.ok_or(TerminalError::InvalidScope)?))
        })
    }
}
