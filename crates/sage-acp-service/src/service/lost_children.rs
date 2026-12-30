use super::AcpService;
use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
};
use sage_acp_store::{AcpChatPage, StoreError, ThreadChat, settle_lost_children};

impl AcpService {
    pub(super) fn compose_lost_children(&self, page: &mut AcpChatPage) -> Result<bool, StoreError> {
        settle_lost_children(page, |owner| self.runs(owner))
    }

    pub fn load_thread(
        &self,
        project_id: &SageProjectId,
        thread_chat_id: &SageChatId,
    ) -> Result<Vec<ThreadChat>, StoreError> {
        sage_acp_store::load_thread(&self.database, project_id, thread_chat_id, |owner| {
            self.runs(owner)
        })
    }

    fn runs(&self, owner: &RuntimeOwner) -> bool {
        self.lane_for(owner)
            .is_some_and(|lane| lane.runtime.runs(owner))
    }
}
