use std::sync::Arc;

use sage_acp_core::{NativeRead, NativeRpcIntent, NativeRpcReply, NativeRpcRequest};
use sage_acp_protocol::{
    codex_protocol::{ChildTurn, MAX_ITEMS, MAX_TURNS},
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::{HostError, RuntimeHost};

use super::AcpService;

const MAX_PAGES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NativeReadError {
    #[error("The harness declined to read this session.")]
    Rejected,
    #[error("This session is too large to read.")]
    TooLarge,
    #[error("The harness can't read sessions right now.")]
    Unavailable,
    #[error("The harness did not answer the read; try again.")]
    RecoveryRequired,
}

#[derive(Debug)]
pub(super) struct PagedTurns {
    pub turns: Vec<ChildTurn>,
    pub truncated: bool,
}

impl AcpService {
    pub(super) fn native_page(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        read: NativeRead,
    ) -> Result<NativeRpcReply, NativeReadError> {
        let abandons = read.abandons_at_deadline();
        let result = host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request: NativeRpcRequest::Read(read),
        });
        if let Err(error) = &result
            && super::session_control::needs_recovery(error, abandons)
        {
            self.retain_config_effect_recovery(owner.clone(), Arc::clone(host));
        }
        page_reply(result)
    }

    pub(super) fn read_turn_pages(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        read: impl Fn(Option<String>) -> NativeRead,
        newest_first: bool,
    ) -> Result<PagedTurns, NativeReadError> {
        follow_turn_pages(
            |cursor| self.native_page(owner, host, read(cursor)),
            newest_first,
        )
    }
}

fn follow_turn_pages(
    mut page: impl FnMut(Option<String>) -> Result<NativeRpcReply, NativeReadError>,
    newest_first: bool,
) -> Result<PagedTurns, NativeReadError> {
    let mut turns = Vec::new();
    let mut items = 0usize;
    let mut cursor = None;
    let mut truncated = true;
    for index in 0..MAX_PAGES {
        let page = match page(cursor) {
            Err(NativeReadError::TooLarge) if newest_first && index > 0 => break,
            reply => match reply? {
                NativeRpcReply::TurnsPage(page) => page,
                _ => return Err(NativeReadError::RecoveryRequired),
            },
        };
        if collect_turns(&mut turns, &mut items, page.turns) {
            break;
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            truncated = false;
            break;
        }
    }
    if truncated && !newest_first {
        return Err(NativeReadError::TooLarge);
    }
    if newest_first {
        turns.reverse();
    }
    Ok(PagedTurns { turns, truncated })
}

fn collect_turns(turns: &mut Vec<ChildTurn>, items: &mut usize, page: Vec<ChildTurn>) -> bool {
    for turn in page {
        *items += turn.items.len();
        if turns.len() == MAX_TURNS || *items > MAX_ITEMS {
            return true;
        }
        turns.push(turn);
    }
    false
}

fn page_reply(
    result: Result<NativeRpcReply, HostError>,
) -> Result<NativeRpcReply, NativeReadError> {
    match result {
        Ok(reply @ (NativeRpcReply::TurnsPage(_) | NativeRpcReply::SessionsPage(_))) => Ok(reply),
        Ok(NativeRpcReply::TooLarge) => Err(NativeReadError::TooLarge),
        Ok(NativeRpcReply::Rejected) => Err(NativeReadError::Rejected),
        Ok(
            NativeRpcReply::GoalApplied
            | NativeRpcReply::GoalCommand(_)
            | NativeRpcReply::Forked(_)
            | NativeRpcReply::Released
            | NativeRpcReply::UsageRead
            | NativeRpcReply::BackgroundTerminals(_)
            | NativeRpcReply::TerminalsStopped
            | NativeRpcReply::Controlled(_)
            | NativeRpcReply::ControlRefused(_)
            | NativeRpcReply::FileRewindPlan(_)
            | NativeRpcReply::McpServers(_)
            | NativeRpcReply::McpSignIn(_),
        ) => Err(NativeReadError::RecoveryRequired),
        Err(HostError::Intent | HostError::State) => Err(NativeReadError::Unavailable),
        Err(_) => Err(NativeReadError::RecoveryRequired),
    }
}
