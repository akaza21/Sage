//! Universal Git checkpoint preview, conflict detection, shared-workspace guard,
//! and atomic `.git/index`-preserving restore across all harnesses.

use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

use sage_acp_core::SessionControlError;
use sage_acp_protocol::{
    contract::{SafeText, SageChatId, SageProjectId, SageTurnId},
    scheduler::RuntimeOwner,
};
use sage_acp_store::{
    RecordPreTurnCheckpoint, RepositoryLeaseOutcome, TurnCheckpointRecord,
    acquire_repository_lease, clear_repository_lease, load_latest_settled_post_tree_oid,
    load_turn_checkpoint, mark_repository_lease_kept, prune_checkpoint_refs,
    record_post_turn_checkpoint, record_pre_turn_checkpoint, registered_project_roots,
    root_has_active_turn, turn_id_for_client_intent,
};
use sage_core::error::{AppError, GitContainmentState};
use sage_db::database::Database;
use sage_git::checkpoints::{
    CapturedCheckpoint, CheckpointRestorePlan, capture_checkpoint, diff_trees,
    restore_checkpoint_tree, snapshot_working_tree_oid,
};
use sage_project::{MAX_PROJECTS, MAX_ROOTS_PER_PROJECT, conservative_overlap_key};
use sage_workspace::Workspace;

use crate::service::{
    AcpService,
    file_rewind::{self, FileRewindPreview},
};

pub const MAX_REWIND_FILES: usize = 1_000;
const PREVIEW_PATHS: usize = 200;
const MAX_REGISTERED_ROOTS: i64 = MAX_PROJECTS * MAX_ROOTS_PER_PROJECT;

pub const WORKSPACE_ACTIVE_TURN_REFUSAL: &str = "Another chat is currently modifying files in this workspace. Wait for it to finish or rewind the conversation only.";
const TOO_MANY_FILES_REFUSAL: &str = "Too many files changed to check them all.";

pub fn plan_to_file_rewind_preview(plan: &CheckpointRestorePlan) -> FileRewindPreview {
    FileRewindPreview {
        files: plan
            .planned_files
            .iter()
            .take(PREVIEW_PATHS)
            .map(|entry| entry.path.clone())
            .collect(),
        file_count: u32::try_from(plan.planned_files.len()).unwrap_or(u32::MAX),
        conflicts: plan.conflicts.iter().take(PREVIEW_PATHS).cloned().collect(),
        conflict_count: u32::try_from(plan.conflicts.len()).unwrap_or(u32::MAX),
        unverified: Vec::new(),
        unverified_count: 0,
    }
}

pub fn restored_files_summary(preview: &FileRewindPreview) -> Option<SafeText<512>> {
    let text = match preview.file_count {
        0 => "No files needed restoring".to_owned(),
        1 => "Restored 1 file".to_owned(),
        count => format!("Restored {count} files"),
    };
    SafeText::new("controlSummary", text).ok()
}

struct CheckpointLease {
    database: Database,
    id: String,
    kept: bool,
}

impl Drop for CheckpointLease {
    fn drop(&mut self) {
        if !self.kept {
            for attempt in 0..2 {
                match clear_repository_lease(&self.database, &self.id) {
                    Ok(()) => return,
                    Err(error) => {
                        tracing::error!(?error, attempt, "checkpoint lease could not be cleared");
                    }
                }
            }
        }
        if let Err(error) = mark_repository_lease_kept(&self.database, &self.id) {
            tracing::error!(
                ?error,
                "checkpoint lease restart hint could not be recorded"
            );
        }
    }
}

fn acquire_checkpoint_lease(
    database: &Database,
    workspace: &Workspace,
) -> Result<CheckpointLease, SessionControlError> {
    let target_path = workspace.root().to_string_lossy();
    let target_key = conservative_overlap_key(workspace.root());
    let Some(roots) = registered_project_roots(database, MAX_REGISTERED_ROOTS)
        .map_err(|_| SessionControlError::RecoveryRequired(None))?
    else {
        return Err(file_rewind::refusal(
            "The project registry exceeds its safety limit.",
        ));
    };
    let mut by_project = BTreeMap::<String, Vec<String>>::new();
    for (project, folder) in roots {
        by_project.entry(project).or_default().push(folder);
    }
    let mut unrelated = BTreeMap::<String, Vec<String>>::new();
    for (project, mut folders) in by_project {
        let overlaps = folders.iter().any(|folder| {
            folder.as_str() == target_path.as_ref()
                || conservative_overlap_key(Path::new(folder)) == target_key
        });
        if !overlaps {
            folders.sort();
            unrelated.insert(project, folders);
        }
    }
    let id = format!("cp-rewind-{}", uuid::Uuid::new_v4());
    match acquire_repository_lease(database, &id, MAX_REGISTERED_ROOTS, &unrelated, &[])
        .map_err(|_| SessionControlError::RecoveryRequired(None))?
    {
        RepositoryLeaseOutcome::Acquired => Ok(CheckpointLease {
            database: database.clone(),
            id,
            kept: false,
        }),
        RepositoryLeaseOutcome::Busy | RepositoryLeaseOutcome::UnverifiedBusy(_) => {
            Err(file_rewind::refusal(WORKSPACE_ACTIVE_TURN_REFUSAL))
        }
        RepositoryLeaseOutcome::RegistryLimit => Err(file_rewind::refusal(
            "The project registry exceeds its safety limit.",
        )),
    }
}

impl AcpService {
    async fn compute_checkpoint_plan(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        turn_id: &SageTurnId,
        workspace: &Workspace,
    ) -> Result<Option<(TurnCheckpointRecord, String, CheckpointRestorePlan)>, SessionControlError>
    {
        let Some(checkpoint) = load_turn_checkpoint(&self.database, turn_id.as_str())
            .map_err(|_| SessionControlError::RecoveryRequired(None))?
        else {
            return Ok(None);
        };
        if checkpoint.project_id != project_id.as_str() || checkpoint.chat_id != chat_id.as_str() {
            return Ok(None);
        }
        let root_str = workspace.root().to_string_lossy();
        if root_has_active_turn(&self.database, &root_str)
            .map_err(|_| SessionControlError::RecoveryRequired(None))?
        {
            return Err(file_rewind::refusal(WORKSPACE_ACTIVE_TURN_REFUSAL));
        }
        let Some(current_tree_oid) = snapshot_working_tree_oid(workspace)
            .await
            .map_err(|_| SessionControlError::Unavailable)?
        else {
            return Ok(None);
        };
        let Some(planned_files) = diff_trees(
            workspace,
            &checkpoint.pre_tree_oid,
            &current_tree_oid,
            MAX_REWIND_FILES,
        )
        .await
        .map_err(|_| SessionControlError::Unavailable)?
        else {
            return Err(file_rewind::refusal(TOO_MANY_FILES_REFUSAL));
        };
        let latest_post = load_latest_settled_post_tree_oid(
            &self.database,
            project_id.as_str(),
            chat_id.as_str(),
            turn_id.as_str(),
        )
        .map_err(|_| SessionControlError::RecoveryRequired(None))?;
        let user_modified_files = if let Some(post_oid) = latest_post {
            let Some(entries) =
                diff_trees(workspace, &post_oid, &current_tree_oid, MAX_REWIND_FILES)
                    .await
                    .map_err(|_| SessionControlError::Unavailable)?
            else {
                return Err(file_rewind::refusal(TOO_MANY_FILES_REFUSAL));
            };
            entries.into_iter().map(|entry| entry.path).collect()
        } else {
            Vec::new()
        };
        let modified_set: HashSet<&str> = user_modified_files.iter().map(String::as_str).collect();
        let conflicts = planned_files
            .iter()
            .filter(|entry| modified_set.contains(entry.path.as_str()))
            .map(|entry| entry.path.clone())
            .collect();
        let plan = CheckpointRestorePlan {
            planned_files,
            user_modified_files,
            conflicts,
            too_large: false,
        };
        Ok(Some((checkpoint, current_tree_oid, plan)))
    }

    pub async fn preview_checkpoint_file_rewind(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        turn_id: &SageTurnId,
        workspace: &Workspace,
    ) -> Result<Option<FileRewindPreview>, SessionControlError> {
        let computed = self
            .compute_checkpoint_plan(project_id, chat_id, turn_id, workspace)
            .await?;
        Ok(computed.map(|(_, _, plan)| plan_to_file_rewind_preview(&plan)))
    }

    pub async fn restore_checkpoint_files(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        turn_id: &SageTurnId,
        workspace: &Workspace,
    ) -> Result<Option<FileRewindPreview>, SessionControlError> {
        let mut lease = acquire_checkpoint_lease(&self.database, workspace)?;
        let Some((checkpoint, current_tree_oid, plan)) = self
            .compute_checkpoint_plan(project_id, chat_id, turn_id, workspace)
            .await?
        else {
            return Ok(None);
        };
        let preview = plan_to_file_rewind_preview(&plan);
        if let Some(refusal) = preview.refusal() {
            return Err(refusal);
        }
        if plan.planned_files.is_empty() {
            return Ok(Some(preview));
        }
        let backup_suffix = format!("pre-rewind-{}", sage_core::time::now_millis().max(0));
        if let Ok(Some(backup)) = capture_checkpoint(workspace, &backup_suffix).await
            && !backup.pruned_refs.is_empty()
        {
            let _ = prune_checkpoint_refs(&self.database, &backup.pruned_refs);
        }
        let restored = restore_checkpoint_tree(
            workspace,
            &checkpoint.pre_tree_oid,
            &current_tree_oid,
            MAX_REWIND_FILES,
        )
        .await;
        if let Err(error) = restored {
            if matches!(
                error,
                AppError::GitContainment {
                    state: GitContainmentState::PotentiallyRunning,
                    ..
                }
            ) {
                lease.kept = true;
            }
            return Err(match error {
                AppError::ResourceLimit(msg) | AppError::InvalidRequest(msg) => {
                    file_rewind::refusal(&msg)
                }
                _ => SessionControlError::RecoveryRequired(None),
            });
        }
        drop(lease);
        Ok(Some(preview))
    }

    pub async fn capture_pre_turn_checkpoint(
        &self,
        workspace: &Workspace,
        client_intent_id: &str,
    ) -> Option<CapturedCheckpoint> {
        let clean: String = client_intent_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '-'
                }
            })
            .take(96)
            .collect();
        let suffix = format!("pre-{}-{clean}", sage_core::time::now_millis().max(0));
        match capture_checkpoint(workspace, &suffix).await {
            Ok(Some(captured)) => {
                if !captured.pruned_refs.is_empty() {
                    let _ = prune_checkpoint_refs(&self.database, &captured.pruned_refs);
                }
                Some(captured)
            }
            Ok(None) => None,
            Err(err) => {
                tracing::debug!(?err, "pre-turn checkpoint skipped");
                None
            }
        }
    }

    pub fn record_turn_checkpoint_for_intent(
        &self,
        owner: &RuntimeOwner,
        client_intent_id: &str,
        workspace: &Workspace,
        captured: CapturedCheckpoint,
    ) -> Option<SageTurnId> {
        let turn_id_raw =
            turn_id_for_client_intent(&self.database, owner.session_id.as_str(), client_intent_id)
                .ok()??;
        let record = RecordPreTurnCheckpoint {
            turn_id: turn_id_raw.clone(),
            project_id: owner.project_id.as_str().to_owned(),
            chat_id: owner.chat_id.as_str().to_owned(),
            session_id: owner.session_id.as_str().to_owned(),
            root_id: workspace.root_id().to_owned(),
            checkpoint_ref: captured.checkpoint_ref,
            pre_tree_oid: captured.tree_oid,
            head_oid: captured.head_oid,
            created_at: sage_core::time::now_millis(),
        };
        if let Err(err) = record_pre_turn_checkpoint(&self.database, &record) {
            tracing::debug!(?err, "pre-turn checkpoint row skipped");
            return None;
        }
        SageTurnId::parse(turn_id_raw).ok()
    }

    pub async fn settle_post_turn_checkpoint(
        &self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        workspace: &Workspace,
    ) {
        self.wait_until_turn_settled(&owner.project_id, &owner.chat_id)
            .await;
        if let Ok(Some(post_oid)) = snapshot_working_tree_oid(workspace).await {
            let _ = record_post_turn_checkpoint(
                &self.database,
                turn_id.as_str(),
                &post_oid,
                sage_core::time::now_millis(),
            );
        }
    }
}
