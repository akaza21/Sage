use sage_acp_protocol::permissions::PermissionIntent;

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

macro_rules! turn_owners {
    ($($command:ty),+ $(,)?) => {
        $(impl<'a> From<&'a $command> for Owner<'a> {
            fn from(command: &'a $command) -> Self {
                Self {
                    project: command.project_id.as_str(),
                    chat: command.chat_id.as_str(),
                    session: command.session_id.as_str(),
                    turn: Some(command.turn_id.as_str()),
                }
            }
        })+
    };
}

turn_owners! {
    ActivityIngressCommand,
    AdapterStoreOwner,
    BrowserOperationProjection,
    FilePairCommand,
    ItemIngressCommand,
    PermissionIntent,
    RequestStateCommand,
    TurnMutationCommand,
    TurnUndoneCommand,
}
