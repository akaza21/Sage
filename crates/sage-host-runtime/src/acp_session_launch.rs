//! Cold ACP session activation (serialized per chat to prevent duplicate cold
//! activations on rapid wake/reconnect `#1437`), fresh session start, and chat notices.

use std::sync::Arc;

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{ClientIntentId, RuntimeEpoch, SageAgentSessionId};
use sage_acp_protocol::intent::{BindingId, ModelId};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::{AdmittedBindingRecord, BindingProjectRoot};
use sage_acp_store::{AcpChatPage, ActivateSessionCommand, StartSessionCommand};
use sage_core::error::AppResult;
use sage_core::sync::lock;
use sage_host_protocol::event::HostEvent;

use crate::acp_config::{resolve_launch_effort_choice, resolve_launch_model_for_session};
use crate::acp_ops::SendPromptRequest;
use crate::acp_session::{
    ColdActivateError, ColdActivateRequest, DirectProjectRoots, FORGETS_EARLIER_MESSAGES,
    format_activation_error, invalid_request,
};
use crate::harness_prewarm::persisted_probe_fingerprint;
use crate::live_config::{wanted, wanted_model};
use crate::local_engine::LocalHostEngine;

const MAX_COLD_ACTIVATION_LOCKS: usize = 64;

impl LocalHostEngine {
    fn cold_activation_mutex(
        &self,
        project_id: &str,
        chat_id: &str,
    ) -> Arc<tokio::sync::Mutex<()>> {
        let mut map = lock(&self.inner.cold_activations);
        if map.len() >= MAX_COLD_ACTIVATION_LOCKS {
            map.retain(|_, mtx| Arc::strong_count(mtx) > 1);
        }
        Arc::clone(
            map.entry((project_id.to_owned(), chat_id.to_owned()))
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    pub(crate) async fn activate_cold_session<'a>(
        &'a self,
        req: ColdActivateRequest<'a>,
    ) -> Result<RuntimeOwner, ColdActivateError> {
        let gate = self.cold_activation_mutex(req.project_id.as_str(), req.chat_id.as_str());
        let _guard = gate.lock().await;
        let owner = RuntimeOwner {
            project_id: req.project_id.clone(),
            chat_id: req.chat_id.clone(),
            session_id: req.session_id.clone(),
            runtime_epoch: req.runtime_epoch,
        };
        if self.inner.acp.session_is_live(&owner) {
            return Ok(owner);
        }
        let admitted = match req.admitted {
            Some(record) => record,
            None => self.resolve_binding_or_heal(req.binding).await?,
        };
        let (_, project_root) = self.admit_project_root(&admitted, req.project_id)?;
        let cmd = ActivateSessionCommand {
            owner,
            expected_projection_revision: req.projection_revision,
            client_intent_id: ClientIntentId::new(),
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
        if let Some(hid) = self.harness_of(admitted.binding_id()).map(|h| h.id) {
            self.set_preferred_harness_id(Some(hid));
        }
        let requested_model = wanted_model(req.model_id.as_deref())
            .and_then(|model| ModelId::new("modelId", model).ok());
        let effort_requested = wanted(req.effort.as_deref()).is_some();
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
                .harness_of(admitted.binding_id())
                .map(|harness| harness.id)
        {
            let now = sage_core::time::now_millis();
            if let Some(fp) = self.inner.harnesses.probe_fingerprint(&hid) {
                let fp_key = persisted_probe_fingerprint(&fp);
                let _ = self
                    .settings()
                    .remember_harness_models_with_fingerprint(&hid, &models, now, &fp_key);
            } else {
                let _ = self.settings().remember_harness_models(&hid, &models, now);
            }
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
        let acp = &self.inner.acp;
        let started = if replace_head {
            acp.switch_session(admitted, project_root, start, true)
                .await
        } else {
            acp.start_session(admitted, project_root, start).await
        }
        .map_err(|e| {
            tracing::warn!(replace_head, raw_error = ?e, "session start/switch failed");
            format_activation_error(self, &req.binding_id, e)
        })?;
        if let Some(choice) = effort_choice
            && !self.inner.acp.remember_start_choice(
                &started.session_id,
                &choice.choice,
                &choice.offered,
            )
        {
            return Err(invalid_request(
                "The chosen thinking level could not be kept. Send again.",
            ));
        }
        let page = self.fresh_page(&page.project_id, &page.chat_id)?;
        let epoch = page
            .session(&started.session_id)
            .and_then(|s| s.runtime_epoch.or(s.next_runtime_epoch))
            .ok_or_else(|| invalid_request("New session has no activatable epoch."))?;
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
        .map_err(|error| error.report(self, binding))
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

    pub(crate) fn warn_model_not_offered(&self, req: &SendPromptRequest, owner: &RuntimeOwner) {
        let model = req.model_id.as_deref().unwrap_or_default().trim();
        self.warn_in_chat(req, owner, |harness| {
            format!("{harness} does not offer the model \"{model}\" any more, so this chat goes on with the model it has.")
        });
    }

    fn warn_in_chat(
        &self,
        req: &SendPromptRequest,
        owner: &RuntimeOwner,
        text: impl FnOnce(&str) -> String,
    ) {
        let harness = self
            .harness_of(&req.binding_id)
            .map_or_else(|| "The agent".to_owned(), |h| h.name);
        if let Err(error) = self.inner.acp.warn_in_chat(owner, text(&harness)) {
            tracing::warn!(?error, "chat notice was not recorded");
        }
    }
}
