use crate::error::{AcpHostError, BrowserAttachmentError};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_browser::AttachmentLease;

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
    fn clear_browser_highlight(&self, label: &str) {
        if let Some(host) = self.browser_host() {
            host.clear_browser_highlight(label);
        }
    }

    fn browser_chat_is_live(&self, project: &SageProjectId, chat: &SageChatId) -> bool {
        sage_workbench_store::chat_is_live_in_active_project(
            &self.database,
            project.as_str(),
            chat.as_str(),
        )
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

    pub fn suspend_browser_tab(&self, label: &str) {
        self.browser_attachments.suspend_tab(label);
    }

    pub fn unload_browser_tab(&self, label: &str) {
        self.browser_attachments.unload_tab(label);
        self.clear_browser_highlight(label);
    }

    pub fn has_active_browser_automation(&self, label: &str) -> bool {
        self.browser_attachments
            .has_active_automation_for_tab(label)
    }

    pub(crate) fn browser_hand_back_generation(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> u64 {
        self.browser_attachments.hand_back_generation(project, chat)
    }

    pub(crate) fn begin_browser_agent_action(&self, label: &str) -> sage_browser::AgentAction<'_> {
        self.browser_attachments.begin_agent_action(label)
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
}
