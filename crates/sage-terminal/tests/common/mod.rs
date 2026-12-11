use std::{
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use sage_acp_protocol::contract::{ProjectGeneration, SageChatId, SageProjectId, SageRootId};
use sage_project::ProjectRootAuthority;
use sage_terminal::{
    ProjectLeaseGuard, TerminalAuthority, TerminalAuthorityFuture, TerminalError, TerminalScope,
};
use sage_workspace::Workspace;

pub(crate) struct TestAuthority {
    pub(crate) project: SageProjectId,
    pub(crate) root_id: SageRootId,
    pub(crate) root_dir: PathBuf,
    pub(crate) generation: AtomicU64,
    pub(crate) valid_chats: Mutex<Vec<SageChatId>>,
}

impl TestAuthority {
    pub(crate) fn new(root_dir: PathBuf, chat: SageChatId) -> Self {
        Self {
            project: SageProjectId::parse("project-1").unwrap(),
            root_id: SageRootId::parse("root-1").unwrap(),
            root_dir,
            generation: AtomicU64::new(0),
            valid_chats: Mutex::new(vec![chat]),
        }
    }

    pub(crate) fn current_generation(&self) -> ProjectGeneration {
        ProjectGeneration::new(self.generation.load(Ordering::SeqCst)).unwrap()
    }

    pub(crate) fn scope(&self, chat: Option<SageChatId>) -> TerminalScope {
        TerminalScope {
            project: self.project.clone(),
            generation: self.current_generation(),
            chat,
        }
    }
}

impl TerminalAuthority for TestAuthority {
    fn lock_project<'a>(
        &'a self,
        project: &'a SageProjectId,
        generation: ProjectGeneration,
    ) -> TerminalAuthorityFuture<'a, ProjectLeaseGuard<'a>> {
        Box::pin(async move {
            if *project != self.project || generation != self.current_generation() {
                return Err(TerminalError::InvalidScope);
            }
            Ok(Box::new(()) as ProjectLeaseGuard<'a>)
        })
    }

    fn resolve_launch_root<'a>(
        &'a self,
        scope: &'a TerminalScope,
    ) -> TerminalAuthorityFuture<'a, (ProjectLeaseGuard<'a>, ProjectRootAuthority)> {
        Box::pin(async move {
            if scope.project != self.project || scope.generation != self.current_generation() {
                return Err(TerminalError::InvalidScope);
            }
            if let Some(chat) = &scope.chat
                && !self.valid_chats.lock().unwrap().contains(chat)
            {
                return Err(TerminalError::InvalidScope);
            }
            let ws = Workspace::open(self.project.as_str(), self.root_id.as_str(), &self.root_dir)
                .map_err(|_| TerminalError::InvalidScope)?;
            let root = ProjectRootAuthority::acquire(
                ws,
                self.project.clone(),
                scope.generation,
                self.root_id.clone(),
            )
            .map_err(|_| TerminalError::InvalidScope)?;
            Ok((Box::new(()) as ProjectLeaseGuard<'a>, root))
        })
    }
}
