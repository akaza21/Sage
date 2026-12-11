use crate::{
    error::{AcpHostError, BrowserAttachmentError},
    service::browser_permission::BrowserPermissionOwner,
};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_browser::{AttachmentLease, BrowserFailure};

#[derive(Debug, PartialEq, Eq)]
enum SweepResult {
    Closed,
    LifecycleOwned,
    Exhausted,
}

async fn sweep_agent_tab<F, Future, Tracked>(
    mut close: F,
    tracked: Tracked,
    retry_delay: std::time::Duration,
    max_attempts: usize,
) -> SweepResult
where
    F: FnMut() -> Future,
    Future: std::future::Future<Output = Result<(), AcpHostError>>,
    Tracked: Fn() -> bool,
{
    for attempt in 1..=max_attempts {
        match close().await {
            Ok(()) => return SweepResult::Closed,
            Err(_) if !tracked() => return SweepResult::Closed,
            Err(AcpHostError::TabUnavailable) => return SweepResult::LifecycleOwned,
            Err(AcpHostError::Failed(error))
                if error == "browser tab unavailable"
                    || error.starts_with(
                        "Browser is still closing; restart Sage before browsing again",
                    ) =>
            {
                return SweepResult::LifecycleOwned;
            }
            Err(_) if attempt == max_attempts => return SweepResult::Exhausted,
            Err(_) => {}
        }
        tokio::time::sleep(retry_delay.saturating_mul(attempt as u32)).await;
    }
    SweepResult::Exhausted
}

impl super::AcpService {
    pub fn suspend_browser_tab(&self, label: &str) {
        self.browser_attachments.suspend_tab(label);
    }

    fn clear_browser_highlight(&self, label: &str) {
        if let Some(host) = self.browser_host() {
            host.clear_browser_highlight(label);
        }
    }

    pub fn enable_browser(&self) {
        let Some(host) = self.host.clone() else {
            return;
        };
        self.browser_attachments
            .set_agent_control_emitter(std::sync::Arc::new(move |tab| {
                host.emit_browser_agent_control(tab);
            }));
        self.browser_enabled
            .store(true, std::sync::atomic::Ordering::Release);
    }

    fn browser_chat_is_live(&self, project: &SageProjectId, chat: &SageChatId) -> bool {
        sage_workbench_store::chat_is_live_in_active_project(
            &self.database,
            project.as_str(),
            chat.as_str(),
        )
    }

    pub fn attach_browser_tab(
        &self,
        project: SageProjectId,
        chat: SageChatId,
        label: &str,
        url: &str,
        revision: u64,
    ) -> Result<(), BrowserAttachmentError> {
        if !self.browser_chat_is_live(&project, &chat) {
            return Err(BrowserAttachmentError::ChatNotLive);
        }
        let previous = self
            .browser_attachments
            .resolve(&project, &chat)
            .map(|lease| lease.tab_label);
        self.browser_attachments
            .attach(project, chat, label, url, revision)?;
        if let Some(previous) = previous {
            self.clear_browser_highlight(&previous);
        }
        Ok(())
    }

    pub fn detach_browser_tab(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> Result<(), BrowserAttachmentError> {
        if let Some(label) = self.browser_attachments.detach(project, chat) {
            self.clear_browser_highlight(&label);
        }
        Ok(())
    }

    pub fn browser_attachment(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> Option<AttachmentLease> {
        if !self.browser_chat_is_live(project, chat) {
            let _ = self.detach_browser_tab(project, chat);
            return None;
        }
        self.browser_attachments.resolve(project, chat)
    }

    pub(crate) fn agent_browser_attachment(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
        tab_number: u64,
    ) -> Option<AttachmentLease> {
        if !self.browser_chat_is_live(project, chat) {
            return None;
        }
        self.browser_attachments
            .agent_resolve(project, chat, session, tab_number)
    }

    pub fn latest_agent_browser_attachment(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
    ) -> Option<AttachmentLease> {
        if !self.browser_chat_is_live(project, chat) {
            return None;
        }
        self.browser_attachments
            .agent_latest(project, chat, session)
    }

    pub fn agent_browser_count(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
    ) -> usize {
        self.browser_attachments.agent_count(project, chat, session)
    }

    fn browser_owner_is_live(&self, owner: &BrowserPermissionOwner) -> bool {
        self.browser_chat_is_live(&owner.project_id, &owner.chat_id)
            && self.browser_owner_precheck_matches(owner)
    }

    pub fn attach_agent_browser_tab(
        &self,
        owner: &BrowserPermissionOwner,
        label: &str,
        url: &str,
        revision: u64,
    ) -> Result<(), BrowserAttachmentError> {
        if !self.browser_owner_is_live(owner) {
            return Err(BrowserAttachmentError::OwnerNotLive);
        }
        self.browser_attachments
            .attach_agent(
                owner.project_id.clone(),
                owner.chat_id.clone(),
                owner.session_id.as_str(),
                label,
                url,
                revision,
            )
            .map_err(Into::into)
    }

    pub fn acquire_pinned_app_lease(
        &self,
        owner: &BrowserPermissionOwner,
        label: &str,
        url: &str,
        revision: u64,
    ) -> Result<AttachmentLease, BrowserFailure> {
        if !self.browser_owner_is_live(owner) {
            return Err(BrowserFailure::Denied);
        }
        self.browser_attachments.attach_pinned_agent(
            owner.project_id.clone(),
            owner.chat_id.clone(),
            owner.session_id.as_str(),
            label,
            url,
            revision,
        )
    }

    pub fn release_pinned_app_lease(&self, tab_number: u64, lease: &AttachmentLease) {
        self.browser_attachments
            .detach_pinned_agent(tab_number, lease);
    }

    pub fn browser_tab_under_user_control(&self, label: &str) -> bool {
        self.browser_attachments.tab_under_user_control(label)
    }

    pub fn detach_agent_browser_tab(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
        tab_number: u64,
    ) {
        self.browser_attachments
            .agent_detach(project, chat, session, tab_number);
    }

    pub fn retire_agent_browser_tab(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
        tab_number: u64,
    ) {
        self.browser_attachments
            .agent_retire(project, chat, session, tab_number);
    }

    pub fn revoke_browser_chat(&self, project: &SageProjectId, chat: &SageChatId) {
        let _ = self.detach_browser_tab(project, chat);
        self.browser_attachments.retire_agent_chat(project, chat);
        if let Some(host) = self.browser_host() {
            for label in self
                .browser_attachments
                .agent_labels_for_chat(project, chat)
            {
                let Some(claim) = self.browser_attachments.agent_claim_sweep(&label) else {
                    continue;
                };
                let host = std::sync::Arc::clone(host);
                let task = std::sync::Arc::clone(&host);
                task.spawn(Box::pin(async move {
                    let _claim = claim;
                    let result = sweep_agent_tab(
                        || host.close_browser_tab(label.clone()),
                        || host.service().browser_attachments.agent_has_label(&label),
                        std::time::Duration::from_secs(2),
                        3,
                    )
                    .await;
                    if result == SweepResult::Exhausted {
                        host.quarantine_browser_tab(&label);
                        tracing::warn!("agent browser cleanup requires app restart");
                    }
                    host.service().revoke_browser_tab(&label);
                }));
            }
            return;
        }
        self.browser_attachments.revoke_agent_chat(project, chat);
    }

    pub(crate) fn revoke_browser_other_projects(&self, active_project: &SageProjectId) {
        for (project, chat) in self.browser_attachments.agent_chats() {
            if &project != active_project {
                self.revoke_browser_chat(&project, &chat);
            }
        }
        for label in self
            .browser_attachments
            .revoke_other_projects(active_project)
        {
            self.clear_browser_highlight(&label);
        }
    }

    pub fn revoke_browser_tab(&self, label: &str) {
        self.browser_attachments.revoke_tab(label);
        self.clear_browser_highlight(label);
    }

    pub fn take_over_browser_tab(&self, label: &str) -> bool {
        let taken = self.browser_attachments.take_over(label);
        if taken {
            self.clear_browser_highlight(label);
        }
        taken
    }

    pub fn hand_back_browser_tab(&self, label: &str) -> bool {
        self.browser_attachments.hand_back(label)
    }

    pub(crate) fn browser_hand_back_generation(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> u64 {
        self.browser_attachments.hand_back_generation(project, chat)
    }

    pub fn browser_joined_popups(&self, opener: &str) -> Vec<String> {
        self.browser_attachments.joined_popups(opener)
    }

    pub(crate) fn begin_browser_agent_action(&self, label: &str) -> sage_browser::AgentAction<'_> {
        self.browser_attachments.begin_agent_action(label)
    }

    pub fn adopt_browser_popup(&self, opener: &str, child: &str, settled: Option<(&str, u64)>) {
        self.browser_attachments
            .adopt_popup(opener, child, settled, &|project, chat, session| {
                self.browser_turn_running(project, chat, session)
            });
    }

    fn browser_turn_running(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
    ) -> bool {
        self.browser_chat_is_live(project, chat)
            && sage_acp_protocol::contract::SageAgentSessionId::parse(session).is_ok_and(
                |session| {
                    self.current_browser_owner(project, chat, &session)
                        .is_some_and(|owner| {
                            self.browser_owner_precheck_matches(&owner)
                                && self.browser_owner_witness_matches(&owner)
                        })
                },
            )
    }

    pub fn end_browser_developer_mode(&self) -> Vec<String> {
        let labels = self.browser_attachments.end_developer_mode();
        for label in &labels {
            self.clear_browser_highlight(label);
        }
        labels
    }

    pub fn browser_agent_control(&self, label: &str) -> Option<sage_browser::AgentControl> {
        self.browser_attachments.agent_control(label)
    }

    pub fn browser_chat_under_user_control(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> bool {
        self.browser_attachments
            .chat_under_user_control(project, chat)
    }

    pub fn browser_navigation_started(&self, label: &str) {
        self.browser_attachments.navigation_started(label);
    }

    pub fn browser_navigation_settled(&self, label: &str, url: &str, revision: u64) {
        self.browser_attachments
            .navigation_settled(label, url, revision);
        self.browser_attachments
            .join_popup(label, url, revision, &|project, chat, session| {
                self.browser_turn_running(project, chat, session)
            });
    }
}
