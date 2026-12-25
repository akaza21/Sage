use super::*;
use sage_acp_core::SessionControlError;

impl AcpService {
    pub(in crate::service) fn claim_undo_lane(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<ActivationClaim<'_>, SessionControlError> {
        let lane = self
            .lanes
            .iter()
            .find(|lane| lane.holds(owner))
            .ok_or(SessionControlError::Unavailable)?;
        let claim = lane.claim().ok_or(SessionControlError::Unavailable)?;
        lane.runtime
            .for_owner(owner)
            .map_err(|_| SessionControlError::Unavailable)?;
        if lane
            .scheduler
            .active()
            .is_none_or(|active| &active.tree != owner || active.turn_reserved)
        {
            return Err(SessionControlError::Unavailable);
        }
        Ok(claim)
    }
}
