use std::time::Instant;

impl super::AcpService {
    pub(super) fn close_agent_tabs_for_shutdown(&self, deadline: Instant) {
        let attachments = &self.browser_attachments;
        attachments.retire_all();
        let Some(host) = self.browser_host() else {
            for (project, chat) in attachments.agent_chats() {
                attachments.revoke_agent_chat(&project, &chat);
            }
            return;
        };
        for label in attachments.agent_all_labels() {
            if Instant::now() >= deadline {
                break;
            }
            let Some(_claim) = attachments.agent_claim_sweep(&label) else {
                continue;
            };
            attachments.agent_retire_label(&label);
            if host.close_browser_tab_for_shutdown(&label).is_ok() {
                self.revoke_browser_tab(&label);
            } else {
                host.quarantine_browser_tab(&label);
            }
        }
    }
}
