//! Inherited fork history loading and session-control error mapping.

use std::collections::HashSet;

use sage_acp_protocol::contract::SageProjectId;
use sage_acp_store::{AcpChatPage, TurnPageCursor};
use sage_core::error::AppError;

use crate::local_engine::LocalHostEngine;

impl LocalHostEngine {
    pub(crate) fn append_inherited_fork_turns(
        &self,
        project: &SageProjectId,
        page: &mut AcpChatPage,
    ) {
        const MAX_FORK_HOPS: usize = 4;
        const PAGE_TURN_CAP: usize = 20;
        let mut child_id = page.chat_id.clone();
        let mut parent_opt = page.forked_from.clone();
        let mut combined = page.turns.as_slice().to_vec();
        let mut combined_sessions = page.sessions.as_slice().to_vec();
        let mut seen: HashSet<String> = combined.iter().map(|t| t.id.as_str().to_owned()).collect();
        let mut seen_sessions: HashSet<String> = combined_sessions
            .iter()
            .map(|s| s.id.as_str().to_owned())
            .collect();
        for _ in 0..MAX_FORK_HOPS {
            let Some(parent_id) = parent_opt.take() else {
                break;
            };
            if combined.len() >= PAGE_TURN_CAP {
                break;
            }
            let Ok(parent_page) = sage_acp_store::load_fork_history(
                self.database(),
                project.clone(),
                parent_id.clone(),
                child_id.clone(),
                None::<TurnPageCursor>,
            ) else {
                break;
            };
            for sess in parent_page.sessions.as_slice() {
                if seen_sessions.insert(sess.id.as_str().to_owned()) {
                    combined_sessions.push(sess.clone());
                }
            }
            for turn in parent_page.turns.as_slice() {
                if combined.len() >= PAGE_TURN_CAP {
                    break;
                }
                if seen.insert(turn.id.as_str().to_owned()) {
                    combined.push(turn.clone());
                }
            }
            child_id = parent_id;
            parent_opt = parent_page.forked_from;
        }
        if combined.len() > page.turns.as_slice().len()
            && let Ok(bounded) = sage_acp_protocol::contract::BoundedVec::new("turns", combined)
        {
            page.turns = bounded;
        }
        if combined_sessions.len() > page.sessions.as_slice().len()
            && let Ok(bounded) =
                sage_acp_protocol::contract::BoundedVec::new("sessions", combined_sessions)
        {
            page.sessions = bounded;
        }
    }
}

pub(crate) fn session_control_err(err: sage_acp_core::SessionControlError) -> AppError {
    use sage_acp_core::SessionControlError;
    match err {
        SessionControlError::Refused(Some(msg))
        | SessionControlError::RecoveryRequired(Some(msg)) => {
            AppError::InvalidRequest(msg.as_str().to_owned())
        }
        SessionControlError::Refused(None) => {
            AppError::InvalidRequest("The harness declined to rewind this turn.".into())
        }
        SessionControlError::Unavailable => AppError::InvalidRequest(
            "Rewind is not available for this turn in the current session state.".into(),
        ),
        SessionControlError::RecoveryRequired(None) => AppError::InvalidRequest(
            "Rewind could not be confirmed; reload the chat and try again.".into(),
        ),
        SessionControlError::Late => AppError::InvalidRequest(
            "This turn changed before rewind ran; reload and try again.".into(),
        ),
    }
}
