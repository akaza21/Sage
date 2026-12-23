use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use sage_acp_protocol::{
    contract::{RequiredText, SageChatId, SageProjectId},
    intent::session_event::{SessionNotice, SessionNoticeLevel},
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::{
    HostCancelIntent, HostError, HostOutcome, HostPromptIntent, HostState, RuntimeHost,
};
use sage_acp_store::{
    ActivateSessionCommand, CloseSessionCommand, SessionNoticeCommand, StoreError,
    store_session_notice,
};

use super::{
    AcpService, CodexLaunchSetupError, CodexSessionError, codex_live::recovery_required,
    session::run_async_in_place,
};
use sage_acp_core::{ProjectionChangedV1, PromptSendError};

const TURN_SETTLE_LIMIT: Duration = Duration::from_secs(5);

impl AcpService {
    pub async fn activate_session(
        &self,
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        command: ActivateSessionCommand,
        project_root: crate::service::registry::BindingProjectRoot,
    ) -> Result<RuntimeOwner, CodexSessionError> {
        self.activate_session_with_full_access(admitted, command, project_root, None)
            .await
    }

    pub async fn activate_session_with_full_access(
        &self,
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        command: ActivateSessionCommand,
        project_root: crate::service::registry::BindingProjectRoot,
        full_access_override: Option<bool>,
    ) -> Result<RuntimeOwner, CodexSessionError> {
        self.title_admission.foreground();
        self.activate_head_session_with_full_access(
            admitted,
            command,
            project_root,
            full_access_override,
        )
        .await
    }

    pub(in crate::service) async fn activate_head_session(
        &self,
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        command: ActivateSessionCommand,
        project_root: crate::service::registry::BindingProjectRoot,
    ) -> Result<RuntimeOwner, CodexSessionError> {
        self.activate_head_session_with_full_access(admitted, command, project_root, None)
            .await
    }

    pub(in crate::service) async fn activate_head_session_with_full_access(
        &self,
        admitted: crate::service::registry::AdmittedBindingRecord<'_>,
        command: ActivateSessionCommand,
        project_root: crate::service::registry::BindingProjectRoot,
        full_access_override: Option<bool>,
    ) -> Result<RuntimeOwner, CodexSessionError> {
        let command = self.continue_head_session(&admitted, command)?;
        let owner = RuntimeOwner {
            project_id: command.project_id.clone(),
            chat_id: command.chat_id.clone(),
            session_id: command.session_id.clone(),
            runtime_epoch: command.runtime_epoch,
        };
        let deadlines = super::codex_live::deadlines()?;
        {
            let (lane, _claim) = self.claim_activation_lane(&owner, deadlines.1)?;
            run_async_in_place(lane.activate_session_with_full_access(
                admitted,
                command,
                project_root,
                deadlines,
                full_access_override,
            ))?;
        }
        self.restore_session_config(&owner)
            .map_err(|_| recovery_required("the session settings could not be restored"))?;
        if !self.session_is_live(&owner) {
            return Err(recovery_required("the agent ended while it was starting"));
        }
        Ok(owner)
    }

    pub fn recover_failed_session(&self, owner: &RuntimeOwner) -> bool {
        self.lane_for(owner)
            .is_some_and(|lane| lane.recover_failed_session(owner))
    }

    pub fn warn_in_chat(&self, owner: &RuntimeOwner, text: String) -> Result<(), StoreError> {
        let text =
            RequiredText::new("text", text).map_err(|_| StoreError::Corrupt("session notice"))?;
        let projection_revision = store_session_notice(
            &self.database,
            &SessionNoticeCommand {
                project_id: owner.project_id.clone(),
                chat_id: owner.chat_id.clone(),
                session_id: owner.session_id.clone(),
                runtime_epoch: owner.runtime_epoch,
                notice: SessionNotice {
                    identity: None,
                    level: SessionNoticeLevel::Warning,
                    diagnostic: false,
                    text,
                    source: None,
                    usage_limit: None,
                },
                now_millis: sage_core::time::now_millis(),
            },
        )?;
        let _ = self.publisher.publish_committed(ProjectionChangedV1 {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            projection_revision,
            child_projection_epoch: 0,
        });
        Ok(())
    }

    pub async fn wait_until_turn_settled(&self, project: &SageProjectId, chat: &SageChatId) {
        let deadline = Instant::now() + TURN_SETTLE_LIMIT;
        while self.turn_is_settling(project, chat) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    pub fn session_is_live(&self, owner: &RuntimeOwner) -> bool {
        self.host_for(owner).is_ok()
    }

    fn turn_is_settling(&self, project: &SageProjectId, chat: &SageChatId) -> bool {
        self.lanes().any(|lane| {
            lane.scheduler.active().is_some_and(|active| {
                &active.tree.project_id == project
                    && &active.tree.chat_id == chat
                    && lane.runtime.for_owner(&active.tree).is_ok_and(|host| {
                        let state = sage_core::blocking::in_place(|| host.state());
                        matches!(state, Ok(HostState::Running))
                    })
            })
        }) && matches!(
            sage_acp_store::latest_active_turn_for_chat(
                &self.database,
                project.as_str(),
                chat.as_str()
            ),
            Ok(None)
        )
    }

    pub fn send_session_turn(
        &self,
        intent: HostPromptIntent,
    ) -> Result<HostOutcome, PromptSendError<CodexSessionError>> {
        self.title_admission.foreground();
        self.restore_session_config(&intent.owner())
            .map_err(|_| PromptSendError::not_started(CodexSessionError::Recovery))?;
        self.lane_for(&intent.owner())
            .ok_or_else(|| PromptSendError::not_started(CodexSessionError::Intent))?
            .send_session_turn(intent)
    }

    pub(crate) fn cancel_session_turn(
        &self,
        intent: HostCancelIntent,
    ) -> Result<HostOutcome, CodexSessionError> {
        match self.lane_for(&intent.owner) {
            Some(lane) => lane.cancel_session_turn(intent),
            None if self.turn_is_terminal(&intent.owner, &intent.turn_id) => {
                Ok(HostOutcome::CancelQueued)
            }
            None => Err(CodexSessionError::Intent),
        }
    }

    pub(in crate::service) fn turn_is_terminal(
        &self,
        owner: &RuntimeOwner,
        turn_id: &sage_acp_protocol::contract::SageTurnId,
    ) -> bool {
        sage_acp_store::turn_is_terminal(
            &self.database,
            &owner.project_id,
            &owner.chat_id,
            &owner.session_id,
            turn_id,
        )
        .unwrap_or(false)
    }

    pub fn close_session(
        &self,
        command: CloseSessionCommand,
    ) -> Result<HostOutcome, CodexSessionError> {
        let owner = RuntimeOwner {
            project_id: command.project_id.clone(),
            chat_id: command.chat_id.clone(),
            session_id: command.session_id.clone(),
            runtime_epoch: command.runtime_epoch,
        };
        self.lane_for(&owner)
            .ok_or(CodexSessionError::Intent)?
            .close_session(command)
    }

    pub fn end_session_natively(&self, owner: RuntimeOwner) -> Result<(), CodexSessionError> {
        self.lane_for(&owner)
            .ok_or(CodexSessionError::Intent)?
            .end_session_natively(owner)
    }

    pub fn dispose_temporary_runtime(
        &self,
        project: &sage_acp_protocol::contract::SageProjectId,
        chat: &sage_acp_protocol::contract::SageChatId,
    ) -> Result<(), CodexSessionError> {
        if !sage_acp_store::chat_is_temporary(&self.database, chat.as_str())
            .map_err(|_| CodexSessionError::Recovery)?
        {
            return Err(CodexSessionError::Intent);
        }
        self.file_stages
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear_chat(project.as_str(), chat.as_str());
        self.revoke_browser_chat(project, chat);
        let lane = self.lanes().find(|lane| {
            lane.scheduler.active().is_some_and(|active| {
                &active.tree.project_id == project && &active.tree.chat_id == chat
            })
        });
        match lane {
            Some(lane) => lane.dispose_temporary_runtime(project, chat),
            None => Ok(()),
        }
    }

    pub(in crate::service) fn retain_config_effect_recovery(
        &self,
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
    ) {
        if let Some(lane) = self.lane_for(&owner) {
            lane.retain_config_effect_recovery(owner, host);
        }
    }

    pub(in crate::service) fn shutdown_codex_recovery(
        &self,
        deadline: Instant,
    ) -> Result<bool, HostError> {
        let mut reclaimed = false;
        let mut failure = None;
        for lane in self.lanes() {
            match lane.shutdown_codex_recovery(deadline) {
                Ok(lane_reclaimed) => reclaimed |= lane_reclaimed,
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
        failure.map_or(Ok(reclaimed), Err)
    }

    pub(in crate::service) fn has_retained_recovery(&self) -> bool {
        self.lanes().any(|lane| {
            lane.codex_recovery
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some()
        })
    }
}

impl super::SessionDispatchError {
    pub fn user_message(&self) -> String {
        match self {
            Self::Binding => {
                "The selected harness is unavailable. Check Settings, Harnesses and try again."
                    .into()
            }
            Self::Operation(op) => op.user_message(),
        }
    }
}

impl CodexSessionError {
    pub fn user_message(&self) -> String {
        match self {
            Self::PromptRefused(msg) => (*msg).to_owned(),
            Self::SignInRequired => "Sign-in required in Settings, Harnesses.".into(),
            Self::Capacity | Self::CapacityAnswering => {
                "Another session is busy right now. Try again in a moment.".into()
            }
            Self::RepositoryBusy(pause) => pause.to_string(),
            Self::RewindUnavailable => self.to_string(),
            Self::Binding(_) => {
                "The selected harness is unavailable. Check Settings, Harnesses and try again."
                    .into()
            }
            Self::ModelGone => {
                "This model is no longer available. Choose another model and send again.".into()
            }
            Self::Intent => "The chat session changed before sending. Try again.".into(),
            Self::DeliveryUnknown => {
                "The harness session reset while sending. The message may have already been delivered, so check the chat before sending it again.".into()
            }
            Self::SteerOutcomeUnknown => {
                "The message timed out; it may have already been delivered.".into()
            }
            Self::LaunchSetup(
                CodexLaunchSetupError::RunnerStartSessionResume
                | CodexLaunchSetupError::RunnerStartSessionLoad,
            ) => {
                "The agent could not reopen this conversation. Send again to retry, or start a new chat. A new chat will not remember this one."
                    .into()
            }
            Self::LaunchFailure(_) | Self::LaunchSetup(_) => {
                "Could not start the harness process. Check Settings, Harnesses and try again."
                    .into()
            }
            Self::Recovery | Self::Session(_) => {
                "The harness session had to reset before sending. Try sending again.".into()
            }
        }
    }
}
