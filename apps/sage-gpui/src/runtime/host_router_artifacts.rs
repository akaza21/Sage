//! Remote artifact and delegated-subthread RPC helpers for `BackendRuntime`.

use std::collections::HashSet;

use sage_acp_service::SubthreadView;
use sage_acp_store::FileEdit;
use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactRecord, ArtifactSummary, CreateAnnotationInput, CreateArtifactInput,
};
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::FileDiff;
use sage_domain::project::ProjectListItem;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{ArtifactOpRequest, ArtifactOpResponse, HostRequest, HostResponse};

use super::{BackendRuntime, ChatTurn};
use crate::shell::chat_search_text::ChatSearchHitRow;

impl BackendRuntime {
    pub(super) fn remote_list_chat_artifacts(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<ArtifactSummary>> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::List {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            }),
        )? {
            HostResponse::ArtifactOp(ArtifactOpResponse::List { items_json }) => items_json
                .into_iter()
                .map(|v| {
                    serde_json::from_value(v).map_err(|e| AppError::InvalidRequest(e.to_string()))
                })
                .collect(),
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::List".into(),
            )),
        }
    }

    pub(super) fn remote_read_artifact(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        version: Option<i64>,
    ) -> AppResult<ArtifactRecord> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::Read {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
                artifact_id: artifact_id.to_owned(),
                version,
            }),
        )? {
            HostResponse::ArtifactOp(ArtifactOpResponse::Read { record_json }) => {
                serde_json::from_value(record_json)
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::Read".into(),
            )),
        }
    }

    pub(super) fn remote_upsert_artifact(
        &self,
        host: HostId,
        input: &CreateArtifactInput,
    ) -> AppResult<ArtifactRecord> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::Upsert {
                project_id: input.project_id.clone(),
                chat_id: input.chat_id.clone(),
                turn_id: input.turn_id.clone(),
                id: input.id.clone(),
                title: input.title.clone(),
                kind: input.kind.as_str().to_owned(),
                language: input.language.clone(),
                content: input.content.clone(),
                summary: input.summary.clone(),
                actionable: input.actionable,
            }),
        )? {
            HostResponse::ArtifactOp(ArtifactOpResponse::Upsert { record_json }) => {
                serde_json::from_value(record_json)
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::Upsert".into(),
            )),
        }
    }

    pub(super) fn remote_add_annotation(
        &self,
        host: HostId,
        input: &CreateAnnotationInput,
    ) -> AppResult<ArtifactAnnotation> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::AddAnnotation {
                id: input.id.clone(),
                project_id: input.project_id.clone(),
                chat_id: input.chat_id.clone(),
                artifact_id: input.artifact_id.clone(),
                version: input.version,
                quote: input.quote.clone(),
                anchor: input.anchor.clone(),
                comment: input.comment.clone(),
            }),
        )? {
            HostResponse::ArtifactOp(ArtifactOpResponse::AddAnnotation { annotation_json }) => {
                serde_json::from_value(annotation_json)
                    .map_err(|e| AppError::InvalidRequest(e.to_string()))
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::AddAnnotation".into(),
            )),
        }
    }

    pub(super) fn remote_artifact_changed(
        &self,
        host: HostId,
        op: ArtifactOpRequest,
    ) -> AppResult<bool> {
        match self.call_host_blocking(host, HostRequest::ArtifactOp(op))? {
            HostResponse::ArtifactOp(ArtifactOpResponse::Changed { changed }) => Ok(changed),
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::Changed".into(),
            )),
        }
    }

    pub(super) fn remote_load_delegated_subthreads(
        &self,
        host: HostId,
        project_id: &str,
        parent_chat_id: &str,
    ) -> AppResult<Vec<SubthreadView>> {
        match self.call_host_blocking(
            host,
            HostRequest::ListDelegatedSubthreads {
                project_id: project_id.to_owned(),
                parent_chat_id: parent_chat_id.to_owned(),
            },
        )? {
            HostResponse::Subthreads { items_json } => items_json
                .into_iter()
                .map(|v| {
                    serde_json::from_value(v).map_err(|e| AppError::InvalidRequest(e.to_string()))
                })
                .collect(),
            _ => Err(AppError::InvalidRequest(
                "unexpected ListDelegatedSubthreads".into(),
            )),
        }
    }

    pub(super) fn spawn_remote_subthread_action(&self, host: HostId, req: HostRequest) {
        let rt = self.clone();
        self.tokio_handle().spawn(async move {
            let _ = rt.call_host(host, req).await;
        });
    }

    pub fn file_edits(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        count: usize,
    ) -> AppResult<Vec<FileEdit>> {
        if self.host_for_project(project_id).is_remote() {
            return Ok(Vec::new());
        }
        self.inner.engine.file_edits(project_id, resource, count)
    }

    pub fn chat_diff(
        &self,
        project_id: &str,
        turn: &ChatTurn,
        resource: &ResourceRef,
        git: AppResult<FileDiff>,
    ) -> (AppResult<FileDiff>, bool) {
        if self.host_for_project(project_id).is_remote() {
            return (git, false);
        }
        self.inner.engine.chat_diff(project_id, turn, resource, git)
    }

    pub fn uncommitted_agent_edits(
        &self,
        project_id: &str,
        root_id: &str,
        changed: &HashSet<String>,
    ) -> AppResult<Vec<(String, FileEdit)>> {
        if self.host_for_project(project_id).is_remote() {
            return Ok(Vec::new());
        }
        self.inner
            .engine
            .uncommitted_agent_edits(project_id, root_id, changed)
    }
}

pub(super) fn search_chats_in_containers(
    containers: &[ProjectListItem],
    raw_query: &str,
    limit: usize,
) -> Vec<ChatSearchHitRow> {
    let needle = raw_query.trim().to_lowercase();
    let mut rows = Vec::new();
    for project in containers {
        let proj_label = if project.name.trim().is_empty() {
            "No project".to_owned()
        } else {
            project.name.clone()
        };
        for chat in &project.rail_chats {
            let title = crate::shell::display_chat_title(&chat.title);
            if needle.is_empty()
                || title.to_lowercase().contains(&needle)
                || proj_label.to_lowercase().contains(&needle)
            {
                rows.push(ChatSearchHitRow {
                    project_id: project.id.clone(),
                    project_name: proj_label.clone(),
                    chat_id: chat.id.clone(),
                    title,
                    snippet: None,
                    updated_at: chat.updated_at.unwrap_or(0),
                    matched_title: true,
                });
            }
        }
    }
    rows.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.chat_id.cmp(&b.chat_id))
    });
    rows.truncate(limit.min(60));
    rows
}

impl BackendRuntime {
    pub fn restore_chat_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => self.inner.engine.restore_chat(project_id, chat_id),
            HostId::Remote(_) => self
                .call_host_blocking(
                    host_id,
                    HostRequest::RestoreChat {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                    },
                )
                .map(|_| ()),
        }
    }

    pub async fn restore_chat_on_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => self.inner.engine.restore_chat(project_id, chat_id),
            HostId::Remote(_) => self
                .call_host(
                    host_id,
                    HostRequest::RestoreChat {
                        project_id: project_id.to_owned(),
                        chat_id: chat_id.to_owned(),
                    },
                )
                .await
                .map(|_| ()),
        }
    }
}
