//! Cold ACP session activation, fresh session start, and chat notices.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    ClientIntentId, ProjectGeneration, RuntimeEpoch, SageAgentSessionId,
};
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::{AdmittedBindingRecord, BindingProjectRoot};
use sage_acp_store::{AcpChatPage, ActivateSessionCommand, StartSessionCommand};
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::HostEvent;

use crate::acp_config::{resolve_launch_effort_choice, resolve_launch_model_for_session};
use crate::acp_ops::SendPromptRequest;
use crate::acp_session::{
    ColdActivateError, ColdActivateRequest, DirectProjectRoots, FORGETS_EARLIER_MESSAGES,
    format_activation_error, invalid_request,
};
use crate::local_engine::LocalHostEngine;

impl LocalHostEngine {
    pub(crate) async fn activate_cold_session<'a>(
        &'a self,
        req: ColdActivateRequest<'a>,
    ) -> Result<RuntimeOwner, ColdActivateError> {
        let admitted = match req.admitted {
            Some(record) => record,
            None => self
                .resolve_binding_or_heal(req.binding)
                .await
                .map_err(ColdActivateError::Setup)?,
        };
        let generation =
            ProjectGeneration::new(1).map_err(|e| ColdActivateError::Setup(invalid_request(e)))?;
        let roots = DirectProjectRoots {
            project_id: req.project_id.clone(),
            generation,
        };
        let project_root = admitted
            .project_root(self.database(), &roots)
            .map_err(|e| {
                tracing::warn!(raw_error = ?e, "project root admission failed");
                ColdActivateError::Setup(AppError::InvalidRequest(
                    "Project folder is unavailable. Reopen the project and try again.".into(),
                ))
            })?;
        let cmd = ActivateSessionCommand {
            project_id: req.project_id.clone(),
            chat_id: req.chat_id.clone(),
            expected_projection_revision: req.projection_revision,
            client_intent_id: ClientIntentId::new(),
            session_id: req.session_id.clone(),
            runtime_epoch: req.runtime_epoch,
            artifact_digest: admitted.identity().binding_digest_hex.to_owned(),
            now_millis: sage_core::time::now_millis(),
        };
        self.inner
            .acp
            .activate_session_with_full_access(
                admitted,
                cmd,
                project_root,
                Some(req.want_full_access),
            )
            .await
            .map_err(ColdActivateError::Session)
    }

    pub(crate) async fn start_new_session(
        &self,
        req: &SendPromptRequest,
        admitted: AdmittedBindingRecord<'_>,
        roots: &DirectProjectRoots,
        project_root: &BindingProjectRoot,
        page: AcpChatPage,
        replace_head: bool,
    ) -> AppResult<(AcpChatPage, SageAgentSessionId, RuntimeEpoch)> {
        let requested_model = req
            .model_id
            .as_deref()
            .filter(|m| !m.trim().is_empty())
            .and_then(|m| ModelId::new("modelId", m).ok());
        let effort_requested = req.effort.as_deref().is_some_and(|e| !e.trim().is_empty());
        let (parsed_model, discovered) = resolve_launch_model_for_session(
            &self.inner,
            roots,
            &admitted,
            &BindingId::new("bindingId", &req.binding_id).map_err(invalid_request)?,
            project_root,
            requested_model,
            effort_requested,
        )
        .await?;
        if discovered
            && let Some(models) = admitted.launch_models(false)
            && let Some(hid) = self
                .harness_definitions()
                .into_iter()
                .find(|h| h.binding_id.as_deref() == Some(admitted.binding_id()))
                .map(|h| h.id)
        {
            let _ = self.settings().remember_harness_models(
                &hid,
                &models,
                sage_core::time::now_millis(),
            );
            self.emit(HostEvent::HarnessModelsReady {
                harness_id: hid,
                models,
            });
        }
        let effort_choice = resolve_launch_effort_choice(
            &self.inner,
            &admitted,
            project_root,
            parsed_model.as_ref(),
            req.effort.as_deref(),
        )?;
        let canonical_binding =
            BindingId::new("bindingId", admitted.binding_id()).map_err(invalid_request)?;
        let start = StartSessionCommand {
            project_id: page.project_id.clone(),
            chat_id: page.chat_id.clone(),
            expected_projection_revision: page.projection_revision,
            client_intent_id: ClientIntentId::new(),
            binding_id: canonical_binding,
            binding_digest: String::new(),
            harness_version: None,
            model_id: parsed_model,
            now_millis: sage_core::time::now_millis(),
        };
        let started_res = if replace_head {
            self.inner
                .acp
                .switch_session(admitted, project_root, start, true)
                .await
        } else {
            self.inner
                .acp
                .start_session(admitted, project_root, start)
                .await
        };
        let started = started_res.map_err(|e| {
            tracing::warn!(replace_head, raw_error = ?e, "session start/switch failed");
            AppError::InvalidRequest(e.user_message())
        })?;
        if let Some(choice) = effort_choice
            && !self.inner.acp.remember_start_choice(
                &started.session_id,
                &choice.choice,
                &choice.offered,
            )
        {
            return Err(AppError::InvalidRequest(
                "The chosen thinking level could not be kept. Send again.".into(),
            ));
        }
        let page = self
            .inner
            .acp
            .load_chat_page(page.project_id, page.chat_id, None)
            .map_err(invalid_request)?;
        let epoch = page
            .sessions
            .as_slice()
            .iter()
            .find(|s| s.id == started.session_id)
            .and_then(|s| s.runtime_epoch.or(s.next_runtime_epoch))
            .ok_or_else(|| {
                AppError::InvalidRequest("New session has no activatable epoch.".into())
            })?;
        Ok((page, started.session_id, epoch))
    }

    pub(crate) async fn continue_in_new_session(
        &self,
        req: &SendPromptRequest,
        binding: &BindingId,
        roots: &DirectProjectRoots,
        project_root: &BindingProjectRoot,
        page: AcpChatPage,
    ) -> AppResult<RuntimeOwner> {
        let admitted = self.resolve_binding_or_heal(binding).await?;
        let (page, session_id, runtime_epoch) = self
            .start_new_session(req, admitted, roots, project_root, page, true)
            .await?;
        self.activate_cold_session(ColdActivateRequest {
            binding,
            admitted: None,
            project_id: &page.project_id,
            chat_id: &page.chat_id,
            projection_revision: page.projection_revision,
            session_id: &session_id,
            runtime_epoch,
            want_full_access: req.access_mode == SessionAccessMode::FullAccess,
        })
        .await
        .map_err(|error| match error {
            ColdActivateError::Session(error) => {
                format_activation_error(self, &req.binding_id, error)
            }
            ColdActivateError::Setup(error) => error,
        })
    }

    pub(crate) fn warn_if_messages_forgotten(&self, req: &SendPromptRequest, owner: &RuntimeOwner) {
        match sage_acp_store::forgets_earlier_messages(self.database(), &owner.session_id) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                tracing::warn!(?error, "earlier messages of the chat could not be checked");
                return;
            }
        }
        self.warn_in_chat(req, owner, |harness| {
            format!("{harness}{FORGETS_EARLIER_MESSAGES}")
        });
    }

    pub(crate) fn warn_effort_not_applied(&self, req: &SendPromptRequest, owner: &RuntimeOwner) {
        let effort = req.effort.as_deref().unwrap_or_default().trim();
        self.warn_in_chat(req, owner, |harness| {
            format!(
                "{harness} reported no thinking levels for this chat, so \"{effort}\" did not apply and it used its own default."
            )
        });
    }

    fn warn_in_chat(
        &self,
        req: &SendPromptRequest,
        owner: &RuntimeOwner,
        text: impl FnOnce(&str) -> String,
    ) {
        let harness = self
            .harness_definitions()
            .into_iter()
            .find(|h| h.binding_id.as_deref() == Some(&req.binding_id))
            .map_or_else(|| "The agent".to_owned(), |h| h.name);
        if let Err(error) = self.inner.acp.warn_in_chat(owner, text(&harness)) {
            tracing::warn!(?error, "chat notice was not recorded");
        }
    }
}
