//! `HostId`-scoped `BackendRuntime` routing for bootstrap, projects, workspace,
//! terminals, harnesses, and data cleanup.

use std::path::PathBuf;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::error::{AppError, AppResult};
use sage_domain::project::{BootstrapSnapshot, ProjectListItem, ProjectSummary};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, RemotePath};
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, ResyncSnapshot, WorkspaceEntryCreateKind, WorkspaceOpRequest,
    WorkspaceOpResponse,
};
use sage_repo_state::RefreshReason;
use sage_workbench_store::{
    CleanupScope, DataCleanupStore, EditorBufferStore as _, StaleChatStore,
};

use super::BackendRuntime;
use crate::agent::right_pane::artifact_model::{SaveOutcome, write_artifact_file};
use crate::shell::chat_search::search_chats_full_text;
use crate::shell::chat_search_text::ChatSearchHitRow;

fn expect_bootstrap(resp: HostResponse, label: &str) -> AppResult<BootstrapSnapshot> {
    match resp {
        HostResponse::Bootstrap(snap) => Ok(*snap),
        _ => Err(AppError::InvalidRequest(format!(
            "unexpected {label} response"
        ))),
    }
}

impl BackendRuntime {
    /// Blocking bridge for GPUI `background_executor` tasks only (never call on UI thread).
    pub fn call_host_blocking(&self, host_id: HostId, req: HostRequest) -> AppResult<HostResponse> {
        self.tokio_handle().block_on(self.call_host(host_id, req))
    }

    pub fn bootstrap_for_host(&self, host_id: HostId) -> AppResult<BootstrapSnapshot> {
        match host_id {
            HostId::Local => self.inner.engine.bootstrap(),
            HostId::Remote(_) => expect_bootstrap(
                self.call_host_blocking(host_id, HostRequest::Bootstrap)?,
                "Bootstrap",
            ),
        }
    }

    pub async fn bootstrap_on_host(&self, host_id: HostId) -> AppResult<BootstrapSnapshot> {
        match host_id {
            HostId::Local => self.inner.engine.bootstrap(),
            HostId::Remote(_) => expect_bootstrap(
                self.call_host(host_id, HostRequest::Bootstrap).await?,
                "Bootstrap",
            ),
        }
    }

    pub async fn resync_snapshot_for_host(
        &self,
        host_id: HostId,
        active_project_id: Option<String>,
        visible_chat_ids: Vec<String>,
    ) -> AppResult<ResyncSnapshot> {
        let req = HostRequest::ResyncSnapshot {
            active_project_id,
            visible_chat_ids,
        };
        match self.call_host(host_id, req).await? {
            HostResponse::ResyncSnapshot(snap) => Ok(*snap),
            _ => Err(AppError::InvalidRequest(
                "unexpected ResyncSnapshot response".into(),
            )),
        }
    }

    pub fn switch_project_for_host(
        &self,
        host_id: HostId,
        target_project_id: &str,
    ) -> AppResult<BootstrapSnapshot> {
        match host_id {
            HostId::Local => self.inner.engine.switch_project(target_project_id),
            HostId::Remote(_) => expect_bootstrap(
                self.call_host_blocking(
                    host_id,
                    HostRequest::SwitchProject {
                        target_project_id: target_project_id.to_owned(),
                    },
                )?,
                "SwitchProject",
            ),
        }
    }

    pub async fn switch_project_on_host(
        &self,
        host_id: HostId,
        target_project_id: &str,
    ) -> AppResult<BootstrapSnapshot> {
        match host_id {
            HostId::Local => self.inner.engine.switch_project(target_project_id),
            HostId::Remote(_) => expect_bootstrap(
                self.call_host(
                    host_id,
                    HostRequest::SwitchProject {
                        target_project_id: target_project_id.to_owned(),
                    },
                )
                .await?,
                "SwitchProject",
            ),
        }
    }

    pub fn create_project_for_host(
        &self,
        host_id: HostId,
        folder: RemotePath,
    ) -> AppResult<BootstrapSnapshot> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .create_project(std::path::Path::new(folder.as_str())),
            HostId::Remote(_) => expect_bootstrap(
                self.call_host_blocking(host_id, HostRequest::CreateProject { folder })?,
                "CreateProject",
            ),
        }
    }

    pub async fn create_project_on_host(
        &self,
        host_id: HostId,
        folder: RemotePath,
    ) -> AppResult<BootstrapSnapshot> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .create_project(std::path::Path::new(folder.as_str())),
            HostId::Remote(_) => expect_bootstrap(
                self.call_host(host_id, HostRequest::CreateProject { folder })
                    .await?,
                "CreateProject",
            ),
        }
    }

    pub fn add_project_root_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        folder: RemotePath,
    ) -> AppResult<ProjectSummary> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .add_project_root(project_id, std::path::Path::new(folder.as_str())),
            HostId::Remote(_) => match self.call_host_blocking(
                host_id,
                HostRequest::AddProjectRoot {
                    project_id: project_id.to_owned(),
                    folder,
                },
            )? {
                HostResponse::ProjectSummary(summary) => Ok(summary),
                _ => Err(AppError::InvalidRequest(
                    "unexpected AddProjectRoot response".into(),
                )),
            },
        }
    }

    pub fn stale_chat_count(&self, scope: CleanupScope) -> AppResult<u64> {
        self.inner.engine.database().stale_chat_count(scope)
    }

    pub fn cleanup_stale_chats(&self, scope: CleanupScope) -> AppResult<Vec<String>> {
        let projects = self.inner.engine.database().stale_projects(scope)?;
        let mut deleted = Vec::new();
        for project in projects {
            if let Ok(outcome) = self.inner.engine.database().clean_up(&project, scope) {
                deleted.extend(outcome.deleted);
            }
        }
        Ok(deleted)
    }

    pub fn forget_published_harness_releases(&self) {
        self.inner.engine.harnesses().forget_published_releases();
    }

    pub fn active_terminal_count(&self) -> usize {
        self.inner
            .engine
            .terminals()
            .active_session_count()
            .unwrap_or(0)
    }

    pub fn close_terminal_project(&self, host_id: HostId, project_id: &str) {
        if host_id.is_local()
            && let Ok(pid) =
                sage_acp_protocol::contract::SageProjectId::parse(project_id.to_owned())
        {
            let _ = self.inner.engine.terminals().close_project(&pid);
        }
    }

    pub fn project_root_display_dir(&self, host_id: HostId, project_id: &str) -> Option<PathBuf> {
        if host_id.is_remote() {
            return None;
        }
        use sage_workbench_store::ProjectRegistryStore as _;
        self.inner
            .engine
            .database()
            .root_records(project_id)
            .ok()?
            .into_iter()
            .next()
            .map(|r| r.absolute_path)
    }

    pub fn save_artifact_file_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        rel_path: &str,
        content: &str,
        overwrite: bool,
    ) -> Result<bool, String> {
        if host_id.is_local() {
            let ws = self
                .primary_workspace(project_id)
                .map_err(|e| e.to_string())?;
            return match write_artifact_file(ws.root(), rel_path, content, overwrite)? {
                SaveOutcome::AlreadyExists => Ok(false),
                SaveOutcome::Written => {
                    self.refresh_repo_state(host_id, project_id, RefreshReason::WorkspaceEdit);
                    Ok(true)
                }
            };
        }
        let resource = ResourceRef {
            root_id: "root-0".to_owned(),
            relative_path: rel_path.to_owned(),
        };
        if !overwrite
            && matches!(
                self.call_host_blocking(
                    host_id,
                    HostRequest::WorkspaceOp(WorkspaceOpRequest::ReadText {
                        project_id: project_id.to_owned(),
                        resource: resource.clone(),
                    }),
                ),
                Ok(HostResponse::WorkspaceOp(WorkspaceOpResponse::ReadText(_)))
            )
        {
            return Ok(false);
        }
        let _ = self.call_host_blocking(
            host_id,
            HostRequest::WorkspaceOp(WorkspaceOpRequest::Create {
                project_id: project_id.to_owned(),
                resource: resource.clone(),
                kind: WorkspaceEntryCreateKind::File,
            }),
        );
        let req = sage_domain::editor::BufferSnapshotRequest {
            resource,
            base: sage_domain::editor::DocumentVersion {
                fingerprint: String::new(),
                byte_len: 0,
                modified_at: None,
            },
            line_ending: "\n".to_owned(),
            encoding: sage_domain::editor::TextEncoding::default(),
            content: content.to_owned(),
            revision: 0,
        };
        self.call_host_blocking(
            host_id,
            HostRequest::WorkspaceOp(WorkspaceOpRequest::EditorSave {
                project_id: project_id.to_owned(),
                request: req,
            }),
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    pub fn unsaved_editor_files(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> AppResult<Vec<ResourceRef>> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .database()
                .unsaved_editor_files(project_id),
            HostId::Remote(_) => Ok(Vec::new()),
        }
    }

    pub fn ensure_chat_pinned_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
    ) -> AppResult<bool> {
        match host_id {
            HostId::Local => self.inner.engine.ensure_chat_pinned(project_id, chat_id),
            HostId::Remote(_) => Ok(false),
        }
    }

    pub(crate) fn saved_access_mode_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        binding: &str,
    ) -> Option<SessionAccessMode> {
        host_id
            .is_local()
            .then(|| {
                self.inner
                    .engine
                    .saved_access_mode(project_id, chat_id, binding)
            })
            .flatten()
    }

    pub fn rename_chat_for_host(
        &self,
        host_id: HostId,
        project_id: &str,
        chat_id: &str,
        title: &str,
    ) -> AppResult<()> {
        match host_id {
            HostId::Local => self.inner.engine.rename_chat(project_id, chat_id, title),
            HostId::Remote(_) => Err(AppError::InvalidRequest(
                "renaming remote threads is not supported yet".into(),
            )),
        }
    }

    pub fn search_chats_full_text_for_host(
        &self,
        host_id: HostId,
        containers: &[ProjectListItem],
        raw_query: &str,
        limit: usize,
    ) -> Vec<ChatSearchHitRow> {
        match host_id {
            HostId::Local => {
                search_chats_full_text(self.inner.engine.database(), containers, raw_query, limit)
            }
            HostId::Remote(_) => search_chats_in_containers(containers, raw_query, limit),
        }
    }
}

fn search_chats_in_containers(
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
