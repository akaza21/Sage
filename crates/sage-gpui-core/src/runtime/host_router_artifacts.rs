//! Remote artifact and delegated-subthread RPC helpers for `BackendRuntime` (`#1386`).

use sage_acp_service::SubthreadView;
use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactRecord, ArtifactSummary, CreateAnnotationInput, CreateArtifactInput,
};
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{ArtifactOpRequest, ArtifactOpResponse, HostRequest, HostResponse};

use super::BackendRuntime;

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

    pub(super) fn remote_search_artifacts(
        &self,
        host: HostId,
        query: &str,
        limit: usize,
    ) -> AppResult<Vec<ArtifactSummary>> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::Search {
                query: query.to_owned(),
                limit,
            }),
        )? {
            HostResponse::ArtifactOp(ArtifactOpResponse::List { items_json }) => items_json
                .into_iter()
                .map(|v| {
                    serde_json::from_value(v).map_err(|e| AppError::InvalidRequest(e.to_string()))
                })
                .collect(),
            _ => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::Search".into(),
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
                anchor_kind: input.anchor_kind.clone(),
                anchor_json: input.anchor_json.clone(),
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

    pub(super) fn remote_search_chat_artifact_ids(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
        query: &str,
        limit: usize,
    ) -> AppResult<Vec<String>> {
        let supports_chat_search = match host {
            HostId::Remote(iid) => self
                .remote_host_capabilities(iid)
                .is_some_and(|c| c.chat_artifact_search),
            HostId::Local => false,
        };
        if supports_chat_search {
            match self.call_host_blocking(
                host,
                HostRequest::ArtifactOp(ArtifactOpRequest::SearchChat {
                    project_id: project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    query: query.to_owned(),
                    limit,
                }),
            )? {
                HostResponse::ArtifactOp(ArtifactOpResponse::Ids { ids }) => return Ok(ids),
                _ => {
                    return Err(AppError::InvalidRequest(
                        "unexpected ArtifactOp::SearchChat".into(),
                    ));
                }
            }
        }
        let needle = query.trim().to_ascii_lowercase();
        let all = self.remote_list_chat_artifacts(host, project_id, chat_id)?;
        if needle.is_empty() {
            return Ok(all.into_iter().take(limit).map(|a| a.id).collect());
        }
        Ok(all
            .into_iter()
            .filter(|a| {
                a.title.to_ascii_lowercase().contains(&needle)
                    || a.summary.to_ascii_lowercase().contains(&needle)
                    || a.id.to_ascii_lowercase().contains(&needle)
            })
            .take(limit)
            .map(|a| a.id)
            .collect())
    }

    pub(super) fn remote_list_chat_artifact_content_digests(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<std::collections::HashMap<String, String>> {
        match self.call_host_blocking(
            host,
            HostRequest::ArtifactOp(ArtifactOpRequest::ListDigests {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            }),
        ) {
            Ok(HostResponse::ArtifactOp(ArtifactOpResponse::Digests { digests })) => {
                Ok(digests.into_iter().collect())
            }
            Ok(_) => Err(AppError::InvalidRequest(
                "unexpected ArtifactOp::ListDigests".into(),
            )),
            Err(AppError::InvalidRequest(_)) => Ok(std::collections::HashMap::new()),
            Err(err) => Err(err),
        }
    }
}
