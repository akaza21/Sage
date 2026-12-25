use crate::HostError;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_store::CloseSessionCommand;

use super::MailboxError;

pub(super) fn owner_bytes(owner: &RuntimeOwner) -> usize {
    owner.id_bytes() + std::mem::size_of::<u64>()
}

pub(super) fn close_bytes(command: &CloseSessionCommand) -> Option<usize> {
    owner_bytes(&command.owner)
        .checked_add(command.client_intent_id.as_str().len())?
        .checked_add(std::mem::size_of::<u64>() + std::mem::size_of::<i64>())
}

pub(super) fn map_mailbox(error: MailboxError) -> HostError {
    match error {
        MailboxError::Full | MailboxError::InvalidChunk => HostError::Capacity,
        MailboxError::Closed => HostError::Closed,
    }
}
