//! Thin delegating facade for projects, chats, artifacts, harness discovery, and overrides.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::MutexGuard;

use sage_acp_core::CustomAcpAgent;
use sage_acp_protocol::contract::SageChatId;
use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactRecord, ArtifactSummary, CreateAnnotationInput, CreateArtifactInput,
};
use sage_core::error::{AppError, AppResult};
use sage_domain::chat::{PinChatRequest, RenameChatRequest};
use sage_domain::project::BootstrapSnapshot;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{ArtifactOpRequest, HostRequest, HostResponse};
use sage_ui_model::ChatRailStatusViewModel;
use sage_workbench_store::{
    CleanupOutcome, CustomAcpAgentDraft, EditorBufferStore as _, HarnessOverride,
    ProjectRegistryStore as _, SavedEditorTabs,
};

use super::host_router_workspace::remote_unsupported;
use super::{BackendRuntime, VerifiedHarnessBinary};

impl BackendRuntime {
    pub(crate) fn load_rail_statuses(
        &self,
        chats: impl IntoIterator<Item = (String, Vec<SageChatId>)>,
    ) -> HashMap<String, ChatRailStatusViewModel> {
        self.inner.engine.load_rail_statuses(chats)
    }

    pub fn sync_active_project_to_acp(&self) {
        self.inner.engine.sync_active_project_to_acp();
    }

    pub fn set_shown_chats(&self, chat_ids: impl IntoIterator<Item = String>) {
        self.inner.engine.set_shown_chats(chat_ids);
    }

    pub fn create_project(&self, folder: &Path) -> AppResult<BootstrapSnapshot> {
        self.inner.engine.create_project(folder)
    }

    pub(super) fn lock_layout(&self) -> MutexGuard<'_, ()> {
        self.inner.engine.lock_layout()
    }

    pub fn create_chat(&self, project_id: &str) -> AppResult<String> {
        self.create_chat_for_host(self.host_for_project(project_id), Some(project_id), None)
    }

    pub fn create_side_thread(&self, project_id: &str, main_chat_id: &str) -> AppResult<String> {
        self.create_chat_for_host(
            self.host_for_project(project_id),
            Some(project_id),
            Some(main_chat_id),
        )
    }

    pub fn create_private_chat_in_background(&self) -> AppResult<String> {
        self.inner.engine.create_private_chat_in_background()
    }

    pub fn create_private_chat(&self) -> AppResult<String> {
        self.inner.engine.create_private_chat()
    }

    pub fn set_private_chat_project(
        &self,
        chat_id: &str,
        project_id: Option<&str>,
    ) -> AppResult<()> {
        self.inner
            .engine
            .set_private_chat_project(chat_id, project_id)
    }

    pub fn rename_chat(&self, project_id: &str, chat_id: &str, title: &str) -> AppResult<()> {
        self.rename_chat_for_host(
            self.host_for_project(project_id),
            project_id,
            chat_id,
            title,
        )
    }

    pub fn rename_chat_request(&self, req: &RenameChatRequest) -> AppResult<()> {
        self.rename_chat(&req.project_id, &req.chat_id, &req.title)
    }

    pub fn toggle_pin_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Pinning threads"));
        }
        self.inner.engine.toggle_pin_chat(project_id, chat_id)
    }

    pub fn toggle_pin_chat_request(&self, req: &PinChatRequest) -> AppResult<()> {
        self.toggle_pin_chat(&req.project_id, &req.chat_id)
    }

    pub fn ensure_chat_pinned(&self, project_id: &str, chat_id: &str) -> AppResult<bool> {
        self.ensure_chat_pinned_for_host(self.host_for_project(project_id), project_id, chat_id)
    }

    pub fn remove_project(&self, project_id: &str) -> AppResult<CleanupOutcome> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let op = HostRequest::RemoveProject {
                project_id: project_id.to_owned(),
            };
            return match self.call_host_blocking(host, op)? {
                HostResponse::ProjectRemoved {
                    deleted_chat_ids,
                    refusal,
                } => Ok(CleanupOutcome {
                    deleted: deleted_chat_ids,
                    refusal: refusal.map(AppError::InvalidRequest),
                }),
                _ => Err(AppError::InvalidRequest(
                    "unexpected RemoveProject response".into(),
                )),
            };
        }
        self.inner.engine.remove_project(project_id)
    }

    pub fn archive_chat(&self, project_id: &str, chat_id: &str) -> AppResult<Vec<String>> {
        self.archive_chat_for_host(self.host_for_project(project_id), project_id, chat_id)
    }

    pub fn restore_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        self.restore_chat_for_host(self.host_for_project(project_id), project_id, chat_id)
    }

    pub fn move_chat(
        &self,
        source_project_id: &str,
        target_project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        let host = self.host_for_project(source_project_id);
        if host.is_remote() {
            if self.host_for_project(target_project_id) != host {
                return Err(remote_unsupported("Moving threads between computers"));
            }
            let _ = self.call_host_blocking(
                host,
                HostRequest::MoveChat {
                    project_id: source_project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    target_project_id: target_project_id.to_owned(),
                },
            )?;
            return Ok(());
        }
        self.inner
            .engine
            .move_chat(source_project_id, target_project_id, chat_id)
    }

    pub fn delete_archived_chat(&self, project_id: &str, chat_id: &str) -> AppResult<Vec<String>> {
        self.delete_archived_chat_for_host(self.host_for_project(project_id), project_id, chat_id)
    }

    pub fn persist_active_chat_id(&self, project_id: &str, chat_id: &str) {
        if self.host_for_project(project_id).is_local() {
            self.inner
                .engine
                .persist_active_chat_id(project_id, chat_id);
        }
    }

    pub fn list_chat_artifacts(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<ArtifactSummary>> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.list_chat_artifacts(project_id, chat_id),
            host => self.remote_list_chat_artifacts(host, project_id, chat_id),
        }
    }

    pub fn read_artifact_with_versions(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        version: Option<i64>,
    ) -> AppResult<ArtifactRecord> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.read_artifact_with_versions(
                project_id,
                chat_id,
                artifact_id,
                version,
            ),
            host => self.remote_read_artifact(host, project_id, chat_id, artifact_id, version),
        }
    }

    pub fn upsert_chat_artifact(&self, input: &CreateArtifactInput) -> AppResult<ArtifactRecord> {
        match self.host_for_project(&input.project_id) {
            HostId::Local => self.inner.engine.upsert_chat_artifact(input),
            host => self.remote_upsert_artifact(host, input),
        }
    }

    pub fn add_artifact_annotation(
        &self,
        input: &CreateAnnotationInput,
    ) -> AppResult<ArtifactAnnotation> {
        match self.host_for_project(&input.project_id) {
            HostId::Local => self.inner.engine.add_artifact_annotation(input),
            host => self.remote_add_annotation(host, input),
        }
    }

    pub fn update_artifact_annotation(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        annotation_id: &str,
        comment: &str,
    ) -> AppResult<bool> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.update_artifact_annotation(
                project_id,
                chat_id,
                artifact_id,
                annotation_id,
                comment,
            ),
            host => self.remote_artifact_changed(
                host,
                ArtifactOpRequest::UpdateAnnotation {
                    project_id: project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    artifact_id: artifact_id.to_owned(),
                    annotation_id: annotation_id.to_owned(),
                    comment: comment.to_owned(),
                },
            ),
        }
    }

    pub fn resolve_artifact_annotation(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        annotation_id: &str,
        resolved: bool,
    ) -> AppResult<bool> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.resolve_artifact_annotation(
                project_id,
                chat_id,
                artifact_id,
                annotation_id,
                resolved,
            ),
            host => self.remote_artifact_changed(
                host,
                ArtifactOpRequest::ResolveAnnotation {
                    project_id: project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    artifact_id: artifact_id.to_owned(),
                    annotation_id: annotation_id.to_owned(),
                    resolved,
                },
            ),
        }
    }

    pub fn delete_artifact_annotation(
        &self,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        annotation_id: &str,
    ) -> AppResult<bool> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.delete_artifact_annotation(
                project_id,
                chat_id,
                artifact_id,
                annotation_id,
            ),
            host => self.remote_artifact_changed(
                host,
                ArtifactOpRequest::DeleteAnnotation {
                    project_id: project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    artifact_id: artifact_id.to_owned(),
                    annotation_id: annotation_id.to_owned(),
                },
            ),
        }
    }

    pub fn rediscover_harnesses_blocking(&self) {
        self.inner.engine.rediscover_harnesses_blocking();
    }

    pub fn recheck_harness_binaries(&self) -> Vec<String> {
        self.inner.engine.recheck_harness_binaries()
    }

    pub fn spawn_harness_discovery(&self) {
        self.inner.engine.spawn_harness_discovery();
    }

    pub fn spawn_refresh_harnesses_and_caches(&self) {
        self.inner.engine.spawn_refresh_harnesses_and_caches();
    }

    pub fn spawn_prewarm_available_harnesses(&self) {
        self.inner.engine.spawn_prewarm_available_harnesses();
    }

    pub fn verify_harness_binary_path(
        &self,
        raw: &str,
        harness_id: Option<&str>,
    ) -> Result<VerifiedHarnessBinary, String> {
        self.inner
            .engine
            .verify_harness_binary_path(raw, harness_id)
            .map_err(|err| err.public_message())
    }

    pub fn harness_overrides(&self) -> Vec<HarnessOverride> {
        self.inner.engine.harness_overrides()
    }

    pub fn save_harness_override(
        &self,
        harness_id: &str,
        binary_path: Option<&str>,
        config_dir: Option<&str>,
    ) -> AppResult<Vec<HarnessOverride>> {
        self.inner
            .engine
            .save_harness_override(harness_id, binary_path, config_dir)
    }

    pub fn custom_acp_agents(&self) -> Vec<CustomAcpAgent> {
        self.inner.engine.custom_acp_agents()
    }

    pub fn save_custom_acp_agent(
        &self,
        draft: CustomAcpAgentDraft,
    ) -> AppResult<Vec<CustomAcpAgent>> {
        self.inner.engine.save_custom_acp_agent(draft)
    }

    pub fn remove_custom_acp_agent(&self, id: &str) -> AppResult<Vec<CustomAcpAgent>> {
        self.inner.engine.remove_custom_acp_agent(id)
    }

    pub(crate) fn load_folder_tabs_data(
        &self,
        project_id: &str,
    ) -> (SavedEditorTabs, Vec<ResourceRef>, HashSet<String>) {
        let saved = self
            .settings()
            .editor_open_tabs(project_id)
            .ok()
            .flatten()
            .unwrap_or_default();
        if self.host_for_project(project_id).is_remote() {
            return (saved, Vec::new(), HashSet::new());
        }
        let unsaved = self
            .database()
            .unsaved_editor_files(project_id)
            .unwrap_or_default();
        let root_ids = self
            .database()
            .root_records(project_id)
            .unwrap_or_default()
            .into_iter()
            .map(|r| r.id)
            .collect();
        (saved, unsaved, root_ids)
    }

    pub(crate) fn load_unsaved_park_folders(
        &self,
        candidates: &[String],
    ) -> Vec<(String, SavedEditorTabs, Vec<ResourceRef>, HashSet<String>)> {
        let Ok(dirty) = self
            .settings()
            .projects_with_unsaved_editor_buffers(self.database())
        else {
            return Vec::new();
        };
        let dirty: HashSet<String> = dirty.into_iter().collect();
        candidates
            .iter()
            .filter(|id| self.host_for_project(id).is_local() && dirty.contains(*id))
            .filter_map(|id| {
                let (saved, unsaved, root_ids) = self.load_folder_tabs_data(id);
                (!unsaved.is_empty()).then(|| (id.clone(), saved, unsaved, root_ids))
            })
            .collect()
    }
}
