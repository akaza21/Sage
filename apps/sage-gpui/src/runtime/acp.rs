//! Project, chat lifecycle, and ACP harness prompt/cancel/permission operations.

use std::path::Path;

use sage_acp_core::Prompt;
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId,
    SageRootId, SageTurnId,
};
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{HostCancelIntent, HostPromptIntent};
use sage_acp_service::{PermissionDecisionIntent, ProjectRoots};
use sage_acp_store::{
    AcpChatPage, ActivateSessionCommand, PrepareTurnCommand, StartSessionCommand,
};
use sage_core::error::{AppError, AppResult};
use sage_db::database::Database;
use sage_domain::chat::{
    ChatDeleteRequest, ChatLifecycleRequest, MoveChatRequest, PinChatRequest, ProjectLayoutRequest,
    RenameChatRequest,
};
use sage_domain::harness::ModelOption;
use sage_domain::project::{BootstrapSnapshot, ProjectSwitchRequest};
use sage_project::{ProjectRootAcquisitionError, ProjectRootAuthority};
use sage_workbench_store::{
    ArchivedChatDeleteStore, ChatArchiveStore, ChatCreateStore, ChatMoveStore, ChatPinStore,
    ChatRenameStore, ProjectCreateStore, ProjectRegistryStore, WorkbenchStore,
};

use super::{BackendEvent, BackendRuntime};

struct DirectProjectRoots {
    project_id: SageProjectId,
    generation: ProjectGeneration,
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

impl BackendRuntime {
    pub fn models_for_harness(&self, harness_id: &str) -> Vec<ModelOption> {
        self.inner.harnesses.models(harness_id).unwrap_or_default()
    }

    pub fn create_project(&self, folder: &Path) -> AppResult<BootstrapSnapshot> {
        let _summary = self.inner.database.create_project_from_root(folder)?;
        self.bootstrap()
    }

    pub fn switch_project(&self, target_project_id: &str) -> AppResult<BootstrapSnapshot> {
        let active = self.inner.database.active_project_id()?.unwrap_or_default();
        let current_layout = self.current_layout_for(&active);
        self.inner.database.switch_project(&ProjectSwitchRequest {
            target_project_id: target_project_id.to_owned(),
            current_layout,
        })?;
        self.bootstrap()
    }

    pub fn create_chat(&self, project_id: &str) -> AppResult<String> {
        let layout = self.current_layout_for(project_id);
        self.inner
            .database
            .create_chat_with_parent(project_id, &layout, None)
    }

    /// Creates a standalone chat without requiring a registered user project folder.
    pub fn create_private_chat(&self) -> AppResult<String> {
        let chat_id = uuid::Uuid::new_v4().to_string();
        let current = self
            .inner
            .database
            .active_project_id()?
            .map(|pid| self.current_layout_for(&pid));
        sage_workbench_store::create_private_chat(
            &self.inner.database,
            current.as_ref(),
            &chat_id,
        )?;
        Ok(chat_id)
    }

    pub fn rename_chat(&self, project_id: &str, chat_id: &str, title: &str) -> AppResult<()> {
        let layout = self.current_layout_for(project_id);
        self.inner.database.rename_chat(&RenameChatRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            title: title.to_owned(),
            current_layout: layout,
        })
    }

    pub fn toggle_pin_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        self.inner.database.pin_chat(&PinChatRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
        })
    }

    /// Idempotently pins `chat_id` in `project_id`; returns `Ok(true)` if the row changed.
    pub fn ensure_chat_pinned(&self, project_id: &str, chat_id: &str) -> AppResult<bool> {
        self.inner.database.set_chat_pinned(
            &PinChatRequest {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            },
            true,
        )
    }

    pub fn archive_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        let layout = self.current_layout_for(project_id);
        self.inner.database.archive_chat(&ChatLifecycleRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        })
    }

    pub fn restore_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        let layout = self.current_layout_for(project_id);
        self.inner.database.restore_chat(&ChatLifecycleRequest {
            project_id: project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        })
    }

    pub fn move_chat(
        &self,
        source_project_id: &str,
        target_project_id: &str,
        chat_id: &str,
    ) -> AppResult<()> {
        let layout = self.current_layout_for(source_project_id);
        self.inner.database.move_chat(&MoveChatRequest {
            project_id: source_project_id.to_owned(),
            target_project_id: target_project_id.to_owned(),
            chat_id: chat_id.to_owned(),
            current_layout: layout,
        })
    }

    pub fn delete_archived_chat(&self, project_id: &str, chat_id: &str) -> AppResult<()> {
        self.inner
            .database
            .delete_archived_chat(&ChatDeleteRequest {
                project_id: project_id.to_owned(),
                chat_id: chat_id.to_owned(),
            })
    }

    pub fn load_chat_page(&self, project_id: &str, chat_id: &str) -> AppResult<AcpChatPage> {
        let project = SageProjectId::parse(project_id)
            .map_err(|err| AppError::InvalidRequest(err.to_string()))?;
        let chat =
            SageChatId::parse(chat_id).map_err(|err| AppError::InvalidRequest(err.to_string()))?;
        self.inner
            .acp
            .load_chat_page(project, chat, None)
            .map_err(|err| AppError::InvalidRequest(err.to_string()))
    }

    /// Starts (if needed), activates, and dispatches a live user prompt turn to the selected harness.
    pub fn send_prompt_async(
        &self,
        project_id: String,
        chat_id: String,
        binding_id: String,
        model_id: Option<String>,
        access_mode: SessionAccessMode,
        prompt_text: String,
    ) {
        let rt = self.clone();
        self.inner.tokio.spawn(async move {
            if let Err(err) = rt
                .send_prompt_inner(
                    &project_id,
                    &chat_id,
                    &binding_id,
                    model_id.as_deref(),
                    access_mode,
                    &prompt_text,
                )
                .await
            {
                tracing::warn!(%project_id, %chat_id, %binding_id, %err, "send_prompt_inner failed");
                rt.emit(BackendEvent::Toast {
                    message: format!("Send failed: {err}"),
                    is_error: true,
                });
            } else {
                rt.emit(BackendEvent::ProjectionChanged {
                    project_id,
                    chat_id,
                });
            }
        });
    }

    pub fn cancel_turn(
        &self,
        project_id: &str,
        chat_id: &str,
        session_id: &str,
        turn_id: &str,
        binding_id: &str,
    ) -> AppResult<()> {
        let owner = RuntimeOwner {
            project_id: SageProjectId::parse(project_id)
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?,
            chat_id: SageChatId::parse(chat_id)
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?,
            session_id: SageAgentSessionId::parse(session_id)
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?,
            runtime_epoch: RuntimeEpoch::new(1)
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?,
        };
        let intent = HostCancelIntent {
            owner,
            turn_id: SageTurnId::parse(turn_id)
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?,
            client_intent_id: ClientIntentId::new(),
            now_millis: sage_core::time::now_millis(),
        };
        let binding = BindingId::new("bindingId", binding_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        self.inner
            .acp
            .dispatch_session_cancel(&binding, intent)
            .map(|_| ())
            .map_err(|_| AppError::InvalidRequest("cancel failed".into()))
    }

    pub fn resolve_permission(&self, intent: PermissionDecisionIntent) -> AppResult<()> {
        self.inner
            .acp
            .resolve_permission_decision(intent)
            .map(|_| ())
            .map_err(|e| AppError::InvalidRequest(format!("permission failed: {e:?}")))
    }

    async fn send_prompt_inner(
        &self,
        project_id: &str,
        chat_id: &str,
        binding_id: &str,
        model_id: Option<&str>,
        access_mode: SessionAccessMode,
        prompt_text: &str,
    ) -> AppResult<()> {
        let proj_id = SageProjectId::parse(project_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let chat_typed =
            SageChatId::parse(chat_id).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let binding = BindingId::new("bindingId", binding_id)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let generation =
            ProjectGeneration::new(1).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let roots = DirectProjectRoots {
            project_id: proj_id.clone(),
            generation,
        };
        let admitted = self.resolve_binding_or_heal(&binding).await?;
        let project_root = admitted
            .project_root(&self.inner.database, &roots)
            .map_err(|e| AppError::InvalidRequest(format!("root admission failed: {e:?}")))?;
        let artifact_digest = admitted.identity().binding_digest_hex.to_owned();

        let mut page = self
            .inner
            .acp
            .load_chat_page(proj_id.clone(), chat_typed.clone(), None)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;

        let default_epoch = || RuntimeEpoch::new(1).expect("epoch 1");
        let existing_session = page.current_session_id.as_ref().and_then(|sid| {
            page.sessions
                .as_slice()
                .iter()
                .find(|s| &s.id == sid)
                .map(|s| (s.id.clone(), s.runtime_epoch.unwrap_or_else(default_epoch)))
        });

        let (session_id, runtime_epoch) = if let Some(pair) = existing_session {
            pair
        } else {
            let requested_model = model_id
                .filter(|m| !m.trim().is_empty())
                .and_then(|m| ModelId::new("modelId", m).ok());
            let (parsed_model, discovered) =
                super::model_discovery::resolve_launch_model_for_session(
                    &self.inner,
                    &roots,
                    &admitted,
                    generation,
                    &binding,
                    &project_root,
                    requested_model,
                )
                .await?;
            if discovered {
                self.emit(BackendEvent::HarnessesUpdated);
            }
            let start = StartSessionCommand {
                project_id: proj_id.clone(),
                chat_id: chat_typed.clone(),
                expected_projection_revision: page.projection_revision,
                client_intent_id: ClientIntentId::new(),
                binding_id: binding.clone(),
                binding_digest: String::new(),
                harness_version: None,
                model_id: parsed_model,
                now_millis: sage_core::time::now_millis(),
            };
            let started = self
                .inner
                .acp
                .start_session(admitted, &project_root, start)
                .await
                .map_err(|e| AppError::InvalidRequest(format!("start session failed: {e:?}")))?;
            page = self
                .inner
                .acp
                .load_chat_page(proj_id.clone(), chat_typed.clone(), None)
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
            let epoch = page
                .sessions
                .as_slice()
                .iter()
                .find(|s| s.id == started.session_id)
                .and_then(|s| s.runtime_epoch)
                .unwrap_or_else(default_epoch);
            (started.session_id, epoch)
        };

        let admitted_act = self.resolve_binding_or_heal(&binding).await?;
        let activate = ActivateSessionCommand {
            project_id: proj_id.clone(),
            chat_id: chat_typed.clone(),
            expected_projection_revision: page.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: session_id.clone(),
            runtime_epoch,
            artifact_digest,
            now_millis: sage_core::time::now_millis(),
        };
        let owner = self
            .inner
            .acp
            .activate_session(admitted_act, activate, project_root)
            .await
            .map_err(|e| super::model_discovery::format_activation_error(self, binding_id, e))?;

        super::model_discovery::apply_session_access_mode(
            &self.inner,
            &owner,
            binding_id,
            access_mode,
        )
        .await?;

        let fresh = self
            .inner
            .acp
            .load_chat_page(proj_id.clone(), chat_typed.clone(), None)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let prompt = Prompt::new("prompt", prompt_text)
            .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
        let intent = HostPromptIntent {
            command: PrepareTurnCommand {
                project_id: owner.project_id,
                project_generation: generation,
                chat_id: owner.chat_id,
                session_id: owner.session_id,
                runtime_epoch: owner.runtime_epoch,
                expected_projection_revision: fresh.projection_revision,
                client_intent_id: ClientIntentId::new(),
                prompt,
                now_millis: sage_core::time::now_millis(),
            },
            access_mode,
        };
        self.inner
            .acp
            .dispatch_session_turn(&binding, intent)
            .map_err(|_| AppError::InvalidRequest("dispatch turn failed".into()))?;
        Ok(())
    }

    async fn resolve_binding_or_heal(
        &self,
        binding: &BindingId,
    ) -> AppResult<sage_acp_service::AdmittedBindingRecord<'_>> {
        if let Ok(record) = self.inner.acp.resolve_session_binding(binding) {
            return Ok(record);
        }
        let rt = self.clone();
        let _ = tokio::task::spawn_blocking(move || rt.rediscover_harnesses_blocking()).await;
        self.inner
            .acp
            .resolve_session_binding(binding)
            .map_err(|e| AppError::InvalidRequest(format!("binding unavailable: {e:?}")))
    }

    fn current_layout_for(&self, project_id: &str) -> ProjectLayoutRequest {
        let matched = self
            .bootstrap()
            .ok()
            .filter(|s| s.project.as_ref().is_some_and(|p| p.id == project_id));
        ProjectLayoutRequest {
            project_id: project_id.to_owned(),
            tabs: matched.as_ref().map(|s| s.tabs.clone()).unwrap_or_default(),
            active_tab_id: matched.as_ref().and_then(|s| s.active_tab_id.clone()),
            selected_root_id: matched.as_ref().and_then(|s| s.selected_root_id.clone()),
            selected_resource: matched.and_then(|s| s.selected_resource),
        }
    }
}
