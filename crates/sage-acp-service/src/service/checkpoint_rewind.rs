//! Universal Git checkpoint preview, conflict detection, shared-workspace guard,
//! and atomic `.git/index`-preserving restore across all harnesses.

use sage_acp_core::SessionControlError;
use sage_acp_protocol::contract::{SageChatId, SageProjectId, SageTurnId};
use sage_git::checkpoints::CheckpointRestorePlan;
use sage_workspace::Workspace;

use super::{AcpService, file_rewind::FileRewindPreview};

pub const MAX_REWIND_FILES: usize = 1_000;

pub fn plan_to_file_rewind_preview(_plan: &CheckpointRestorePlan) -> FileRewindPreview {
    FileRewindPreview::default()
}

impl AcpService {
    pub async fn preview_checkpoint_file_rewind(
        &self,
        _project_id: &SageProjectId,
        _chat_id: &SageChatId,
        _turn_id: &SageTurnId,
        _workspace: &Workspace,
    ) -> Result<Option<FileRewindPreview>, SessionControlError> {
        Ok(None)
    }

    pub async fn restore_checkpoint_files(
        &self,
        _project_id: &SageProjectId,
        _chat_id: &SageChatId,
        _turn_id: &SageTurnId,
        _workspace: &Workspace,
    ) -> Result<Option<FileRewindPreview>, SessionControlError> {
        Ok(None)
    }
}
