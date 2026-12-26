//! Pure DTOs and request/response value types used by `LocalHostEngine` methods.

use std::collections::HashSet;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ProjectGeneration, ProjectionRevision, RuntimeEpoch, SageAgentSessionId, SageChatId,
    SageProjectId, SageRootId,
};
use sage_acp_protocol::intent::{BindingId, ImageMediaType};
use sage_acp_service::{AdmittedBindingRecord, ProjectRoots};
use sage_core::error::AppError;
use sage_db::database::Database;
use sage_domain::resource::ResourceRef;
use sage_git::worktrees::Worktree;
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority};
use sage_workbench_store::ProjectRegistryStore as _;

pub use sage_workspace::search::WorkspaceSearchMatch as SearchHit;

pub type ChatTurn = (String, Option<String>);
pub type SaveFirst = Box<dyn FnOnce() + Send>;

pub struct SendPromptRequest {
    pub project_id: String,
    pub chat_id: String,
    pub binding_id: String,
    pub model_id: Option<String>,
    pub effort: Option<String>,
    pub access_mode: SessionAccessMode,
    pub prompt_text: String,
    pub images: Vec<(ImageMediaType, Vec<u8>)>,
}

pub struct SteerTurnRequest {
    pub project_id: String,
    pub chat_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub binding_id: String,
    pub queue_id: u64,
    pub prompt_text: String,
    pub images: Vec<(ImageMediaType, Vec<u8>)>,
    pub plans_under: Option<SessionAccessMode>,
}

#[derive(Debug, Clone, Copy)]
pub struct ChildTranscriptRequest<'a> {
    pub project_id: &'a str,
    pub chat_id: &'a str,
    pub session_id: &'a str,
    pub runtime_epoch: RuntimeEpoch,
    pub item_id: &'a str,
    pub child_thread_id: &'a str,
}

pub(crate) struct HeldSends {
    pub(crate) chats_holding_sends: tokio::sync::watch::Sender<Vec<String>>,
    pub(crate) chat_id: String,
}

impl Drop for HeldSends {
    fn drop(&mut self) {
        self.chats_holding_sends.send_modify(|held| {
            if let Some(index) = held.iter().position(|chat_id| *chat_id == self.chat_id) {
                held.swap_remove(index);
            }
        });
    }
}

pub(crate) struct DirectProjectRoots {
    pub(crate) project_id: SageProjectId,
    pub(crate) generation: ProjectGeneration,
}

impl ProjectRoots for DirectProjectRoots {
    fn project_id(&self) -> &SageProjectId {
        &self.project_id
    }

    fn root_authority(
        &self,
        database: &Database,
        root_id: &SageRootId,
    ) -> Result<ProjectRootAuthority, ProjectRootAcquisitionError> {
        database.project_root_authority_for(&self.project_id, self.generation, root_id)
    }
}

pub(crate) enum ColdActivateError {
    Setup(AppError),
    Session(sage_acp_service::CodexSessionError),
}

pub(crate) struct ColdActivateRequest<'a> {
    pub binding: &'a BindingId,
    pub admitted: Option<AdmittedBindingRecord<'a>>,
    pub project_id: &'a SageProjectId,
    pub chat_id: &'a SageChatId,
    pub projection_revision: ProjectionRevision,
    pub session_id: &'a SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
    pub want_full_access: bool,
}

#[derive(Clone)]
pub struct ProjectWorktree {
    pub worktree: Worktree,
    pub opens: Option<String>,
    pub used_by: Vec<String>,
}

pub struct WorktreeUsers {
    pub projects: Vec<String>,
    pub open_files: Vec<(String, ResourceRef)>,
    pub done_threads: HashSet<String>,
}

#[derive(Default)]
pub struct FileQuery {
    pub text: String,
    pub limit: usize,
    pub generation: Option<u64>,
    pub session: u64,
    pub recent: Vec<ResourceRef>,
}
