//! Host-scoped zero-body artifact overview, paged listing, search, and chat existence (`#1386`, `#1387`, `#1420`).

use std::collections::HashMap;

use sage_core::artifacts::{ArtifactRecord, ArtifactSummary};
use sage_core::error::{AppError, AppResult};
use sage_db::artifacts::{ArtifactListCursor, ArtifactListPage, ChatArtifactOverview};
use sage_host_protocol::id::HostId;

use super::BackendRuntime;

impl BackendRuntime {
    pub fn list_chat_artifacts_for_host(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<Vec<ArtifactSummary>> {
        match host {
            HostId::Local => self.inner.engine.list_chat_artifacts(project_id, chat_id),
            remote => self.remote_list_chat_artifacts(remote, project_id, chat_id),
        }
    }

    pub fn read_artifact_with_versions_for_host(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
        artifact_id: &str,
        version: Option<i64>,
    ) -> AppResult<ArtifactRecord> {
        match host {
            HostId::Local => self.inner.engine.read_artifact_with_versions(
                project_id,
                chat_id,
                artifact_id,
                version,
            ),
            remote => self.remote_read_artifact(remote, project_id, chat_id, artifact_id, version),
        }
    }

    pub fn chat_artifact_overview_for_host(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
        top_limit: usize,
    ) -> AppResult<ChatArtifactOverview> {
        match host {
            HostId::Local => self
                .inner
                .engine
                .chat_artifact_overview(project_id, chat_id, top_limit),
            remote => {
                let all = self.remote_list_chat_artifacts(remote, project_id, chat_id)?;
                let total_count = all.len();
                let unresolved_annotation_total =
                    all.iter().map(|a| a.unresolved_annotation_count).sum();
                let resolved_annotation_total =
                    all.iter().map(|a| a.resolved_annotation_count).sum();
                let top_items = all.into_iter().take(top_limit).collect();
                Ok(ChatArtifactOverview {
                    total_count,
                    unresolved_annotation_total,
                    resolved_annotation_total,
                    top_items,
                })
            }
        }
    }

    pub fn list_chat_artifact_content_digests_for_host(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<HashMap<String, String>> {
        match host {
            HostId::Local => self
                .inner
                .engine
                .list_chat_artifact_content_digests(project_id, chat_id),
            remote => self.remote_list_chat_artifact_content_digests(remote, project_id, chat_id),
        }
    }

    pub fn search_chat_artifact_ids_for_host(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
        query: &str,
        limit: usize,
    ) -> AppResult<Vec<String>> {
        match host {
            HostId::Local => self
                .inner
                .engine
                .search_chat_artifact_ids(project_id, chat_id, query, limit),
            remote => {
                self.remote_search_chat_artifact_ids(remote, project_id, chat_id, query, limit)
            }
        }
    }

    pub fn list_chat_artifacts_page_for_host(
        &self,
        host: HostId,
        project_id: &str,
        chat_id: &str,
        cursor: Option<&ArtifactListCursor>,
        limit: usize,
    ) -> AppResult<ArtifactListPage> {
        match host {
            HostId::Local => self
                .inner
                .engine
                .list_chat_artifacts_page(project_id, chat_id, cursor, limit),
            remote => {
                let all = self.remote_list_chat_artifacts(remote, project_id, chat_id)?;
                let filtered: Vec<ArtifactSummary> = match cursor {
                    Some(cur) => all
                        .into_iter()
                        .filter(|a| {
                            a.updated_at < cur.updated_at
                                || (a.updated_at == cur.updated_at && a.id > cur.id)
                        })
                        .collect(),
                    None => all,
                };
                let page_limit = limit.max(1);
                let has_more = filtered.len() > page_limit;
                let items: Vec<ArtifactSummary> = filtered.into_iter().take(page_limit).collect();
                let next_cursor = has_more
                    .then(|| {
                        items.last().map(|last| ArtifactListCursor {
                            updated_at: last.updated_at,
                            id: last.id.clone(),
                        })
                    })
                    .flatten();
                Ok(ArtifactListPage {
                    items,
                    next_cursor,
                    has_more,
                })
            }
        }
    }

    pub fn chat_exists_for_host(&self, host: HostId, chat_id: &str) -> AppResult<bool> {
        match host {
            HostId::Local => sage_acp_store::chat_exists(self.database(), chat_id)
                .map_err(|e| AppError::InvalidRequest(e.to_string())),
            HostId::Remote(_) => Ok(true),
        }
    }

    /// Cancellable chat-page reader for background older-artifact discovery (`#1387`).
    /// Drops in-flight remote `LoadChatPage` futures promptly when `cancel` fires.
    pub fn load_chat_page_with_cursor_for_host_cancellable(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        cursor: Option<sage_acp_store::TurnPageCursor>,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> AppResult<sage_acp_store::AcpChatPage> {
        use std::sync::atomic::Ordering;
        if cancel.load(Ordering::Acquire) {
            return Err(AppError::TaskInterrupted("page scan cancelled".into()));
        }
        if host_id.is_local() {
            return self
                .inner
                .engine
                .load_chat_page_with_cursor(project_id, chat_id, cursor);
        }
        self.tokio_handle().block_on(async {
            let rpc = self.load_chat_page_with_cursor_on_host(host_id, project_id, chat_id, cursor);
            let wait_cancel = async {
                loop {
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            };
            tokio::select! {
                biased;
                () = wait_cancel => Err(AppError::TaskInterrupted("page scan cancelled".into())),
                resp = rpc => resp,
            }
        })
    }
}
