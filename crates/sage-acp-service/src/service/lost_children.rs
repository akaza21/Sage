use super::AcpService;
use sage_acp_store::{
    projection::AcpChatPage,
    store::{StoreError, child_transcript::settle_lost_children},
};

impl AcpService {
    pub(super) fn compose_lost_children(&self, page: &mut AcpChatPage) -> Result<(), StoreError> {
        settle_lost_children(page, |owner| {
            self.lane_for(owner)
                .is_some_and(|lane| lane.runtime.runs(owner))
        })
    }
}
