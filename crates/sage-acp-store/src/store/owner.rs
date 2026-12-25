use sage_acp_protocol::{permissions::PermissionIntent, scheduler::RuntimeOwner};

use super::{
    ActivityIngressCommand, AdapterStoreOwner, ItemIngressCommand, RequestStateCommand,
    TurnMutationCommand, snapshots::FilePairCommand, turn_undo::TurnUndoneCommand,
};
use crate::projection::BrowserOperationProjection;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Owner<'a> {
    pub(crate) project: &'a str,
    pub(crate) chat: &'a str,
    pub(crate) session: &'a str,
    pub(crate) turn: Option<&'a str>,
}

impl<'a> Owner<'a> {
    pub(crate) fn session(project: &'a str, chat: &'a str, session: &'a str) -> Self {
        Self {
            project,
            chat,
            session,
            turn: None,
        }
    }

    pub(crate) fn with_turn(self, turn: &'a str) -> Self {
        Self {
            turn: Some(turn),
            ..self
        }
    }
}

impl<'a> From<&'a RuntimeOwner> for Owner<'a> {
    fn from(owner: &'a RuntimeOwner) -> Self {
        Self::session(
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
        )
    }
}

impl<'a> From<&'a BrowserOperationProjection> for Owner<'a> {
    fn from(operation: &'a BrowserOperationProjection) -> Self {
        Self::session(
            operation.project_id.as_str(),
            operation.chat_id.as_str(),
            operation.session_id.as_str(),
        )
        .with_turn(operation.turn_id.as_str())
    }
}

macro_rules! turn_owners {
    ($($command:ty),+ $(,)?) => {
        $(impl<'a> From<&'a $command> for Owner<'a> {
            fn from(command: &'a $command) -> Self {
                Self::from(&command.owner).with_turn(command.turn_id.as_str())
            }
        })+
    };
}

turn_owners! {
    ActivityIngressCommand,
    AdapterStoreOwner,
    FilePairCommand,
    ItemIngressCommand,
    PermissionIntent,
    RequestStateCommand,
    TurnMutationCommand,
    TurnUndoneCommand,
}
