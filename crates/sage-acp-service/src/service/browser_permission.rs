use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use sage_acp_core::ProjectionChangedV1;
use sage_acp_protocol::{
    contract::{
        RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId,
        SageTurnId,
    },
    lifecycle::ServerRequestState,
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::{HostError, TurnNotice};
use sage_acp_store::{RequestStateCommand, StoreMutation};
use sage_browser::{
    BrowserAuthority, BrowserPermissionChoice, BrowserPermissionDecider, BrowserPermissionPrompt,
};
use sage_core::limits::LIMITS;

use super::stored_session::commit_control;

const MAX_PENDING: usize = 16;
const PROMPTED_OPERATIONS: [&str; 9] = [
    "openTab",
    "navigate",
    "snapshotPage",
    "act",
    "waitFor",
    "screenshot",
    "readConsole",
    "readNetwork",
    "cdp",
];

#[derive(Clone, PartialEq, Eq)]
pub struct BrowserPermissionOwner {
    pub owner: RuntimeOwner,
    pub turn_id: SageTurnId,
    pub binding_digest: String,
}

pub(super) struct PendingBrowserPermission {
    pub(super) owner: BrowserPermissionOwner,
    pub(super) sender: mpsc::SyncSender<BrowserPermissionChoice>,
    pub(super) live: Arc<dyn Fn() -> bool + Send + Sync>,
    pub(super) elevated: bool,
}

pub struct ServiceBrowserPermissionDecider<'a> {
    pub service: &'a super::AcpService,
    pub owner: BrowserPermissionOwner,
    pub authority: BrowserAuthority,
    pub attachment: Option<sage_browser::AttachmentLease>,
}

impl BrowserPermissionDecider for ServiceBrowserPermissionDecider<'_> {
    fn decide(&mut self, prompt: &BrowserPermissionPrompt) -> BrowserPermissionChoice {
        let Some(live) = self.authority.liveness_for(prompt) else {
            return BrowserPermissionChoice::Deny;
        };
        let attachment = self.attachment.clone();
        self.service
            .request_browser_permission(self.owner.clone(), prompt, move || {
                live() && attachment.as_ref().is_none_or(|lease| lease.is_live())
            })
    }
}

impl super::AcpService {
    pub fn browser_owner_witness_matches(&self, owner: &BrowserPermissionOwner) -> bool {
        self.lanes().any(|lane| {
            lane.scheduler.active().is_some_and(|active| {
                active.tree == owner.owner
                    && active.turn_id.as_ref() == Some(&owner.turn_id)
                    && lane.runtime.for_owner(&active.tree).is_ok()
            })
        })
    }

    pub fn browser_owner_precheck_matches(&self, owner: &BrowserPermissionOwner) -> bool {
        let runtime = &owner.owner;
        self.current_browser_owner(&runtime.project_id, &runtime.chat_id, &runtime.session_id)
            .is_some_and(|current| current == *owner)
    }

    pub fn current_browser_owner(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
        session_id: &SageAgentSessionId,
    ) -> Option<BrowserPermissionOwner> {
        let active = self
            .lanes()
            .filter_map(|lane| lane.scheduler.active())
            .find(|active| {
                &active.tree.project_id == project_id
                    && &active.tree.chat_id == chat_id
                    && &active.tree.session_id == session_id
            });
        let turn_id = active.as_ref().and_then(|active| active.turn_id.as_ref());
        let (turn_id, epoch, binding_digest) = sage_acp_store::current_browser_owner_row(
            &self.database,
            project_id.as_str(),
            chat_id.as_str(),
            session_id.as_str(),
            turn_id.map(|id| id.as_str()),
        )
        .ok()??;
        Some(BrowserPermissionOwner {
            owner: RuntimeOwner {
                project_id: project_id.clone(),
                chat_id: chat_id.clone(),
                session_id: session_id.clone(),
                runtime_epoch: RuntimeEpoch::new(u64::try_from(epoch).ok()?).ok()?,
            },
            turn_id: SageTurnId::parse(turn_id).ok()?,
            binding_digest,
        })
    }

    pub fn permission_request_kind(
        &self,
        owner: &BrowserPermissionOwner,
        request_id: &SageServerRequestId,
    ) -> Result<String, HostError> {
        sage_acp_store::server_request_kind(
            &self.database,
            &owner.owner,
            owner.turn_id.as_str(),
            request_id.as_str(),
        )
        .map_err(|_| HostError::RecoveryRequired)?
        .ok_or(HostError::Intent)
    }

    pub fn resolve_browser_permission_decision(
        &self,
        owner: BrowserPermissionOwner,
        request_id: SageServerRequestId,
        choice: BrowserPermissionChoice,
    ) -> Result<(), HostError> {
        if !is_browser_request_kind(&self.permission_request_kind(&owner, &request_id)?) {
            return Err(HostError::Intent);
        }
        let pending = {
            let mut requests = self
                .browser_permissions
                .lock()
                .map_err(|_| HostError::RecoveryRequired)?;
            let answers = requests.get(&request_id).is_some_and(|pending| {
                pending.owner.owner == owner.owner
                    && pending.owner.turn_id == owner.turn_id
                    && choice_fits(pending.elevated, choice)
            });
            if !answers {
                return Err(HostError::Intent);
            }
            requests.remove(&request_id).ok_or(HostError::Intent)?
        };
        if !(pending.live)() || !self.browser_turn_live(&pending.owner) {
            self.cancel_browser_permission(&pending.owner, &request_id);
            return Err(HostError::Intent);
        }
        self.transition_browser_permission(&pending.owner, &request_id, choice)?;
        let _ = pending.sender.send(choice);
        Ok(())
    }

    pub(crate) fn request_browser_permission(
        &self,
        owner: BrowserPermissionOwner,
        prompt: &BrowserPermissionPrompt,
        still_live: impl Fn() -> bool + Send + Sync + 'static,
    ) -> BrowserPermissionChoice {
        self.ask_browser_permission(owner, prompt, Arc::new(still_live))
            .unwrap_or(BrowserPermissionChoice::Deny)
    }

    fn ask_browser_permission(
        &self,
        owner: BrowserPermissionOwner,
        prompt: &BrowserPermissionPrompt,
        live: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Option<BrowserPermissionChoice> {
        if prompt.scope.session_id != owner.owner.session_id.as_str()
            || (prompt.scope.tab_id == 0 && prompt.operation != "openTab")
            || !PROMPTED_OPERATIONS.contains(&prompt.operation)
            || !live()
            || !self.browser_turn_live(&owner)
        {
            return None;
        }
        let request_id = SageServerRequestId::new();
        let intent = local_intent(&owner, prompt, &request_id)?;
        let (sender, receiver) = mpsc::sync_channel(1);
        {
            let mut pending = self.browser_permissions.lock().ok()?;
            if pending.len() >= MAX_PENDING {
                return None;
            }
            pending.insert(
                request_id.clone(),
                PendingBrowserPermission {
                    owner: owner.clone(),
                    sender,
                    live: Arc::clone(&live),
                    elevated: prompt.operation == "cdp",
                },
            );
        }
        let within_ms = LIMITS.deadlines_ms.ordinary_rpc;
        let committed = commit_control(&self.journal, within_ms, |now_millis| {
            StoreMutation::ReceivePermission { intent, now_millis }
        });
        let Ok(commit) = committed else {
            self.forget_browser_permission(&request_id);
            return None;
        };
        let _ = self.publisher.publish_committed_with(
            ProjectionChangedV1::for_owner(&owner.owner, commit.projection_revision),
            TurnNotice::Possible,
        );
        let deadline = Instant::now() + Duration::from_secs(300);
        let may_run = || live() && self.browser_turn_live(&owner);
        while may_run() && Instant::now() < deadline {
            match receiver.recv_timeout(Duration::from_millis(25)) {
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                answer => return answer.ok().filter(|_| may_run()),
            }
        }
        self.cancel_browser_permission(&owner, &request_id);
        None
    }

    fn browser_turn_live(&self, owner: &BrowserPermissionOwner) -> bool {
        sage_acp_store::browser_turn_is_live(
            &self.database,
            &owner.owner,
            owner.turn_id.as_str(),
            &owner.binding_digest,
        )
        .unwrap_or(false)
    }

    fn forget_browser_permission(&self, request_id: &SageServerRequestId) {
        if let Ok(mut pending) = self.browser_permissions.lock() {
            pending.remove(request_id);
        }
    }

    fn cancel_browser_permission(
        &self,
        owner: &BrowserPermissionOwner,
        request_id: &SageServerRequestId,
    ) {
        self.forget_browser_permission(request_id);
        let _ =
            self.transition_browser_permission(owner, request_id, BrowserPermissionChoice::Deny);
    }

    pub(super) fn transition_browser_permission(
        &self,
        owner: &BrowserPermissionOwner,
        request_id: &SageServerRequestId,
        choice: BrowserPermissionChoice,
    ) -> Result<(), HostError> {
        use ServerRequestState::*;
        let states = match choice {
            BrowserPermissionChoice::Deny => [
                DeclinePending,
                DeclineCommitted,
                ResponseQueued,
                ResolvedDeclined,
            ],
            BrowserPermissionChoice::AllowOnce
            | BrowserPermissionChoice::AllowForOriginSession
            | BrowserPermissionChoice::AllowDeveloperMode => [
                AllowPending,
                AllowCommitted,
                ResponseQueued,
                ResolvedAllowed,
            ],
        };
        states.into_iter().try_for_each(|state| {
            self.commit_request_state(|now_millis| RequestStateCommand {
                owner: owner.owner.clone(),
                turn_id: owner.turn_id.clone(),
                request_id: request_id.clone(),
                state,
                kept_answers: None,
                user_deny_note: None,
                now_millis,
            })
        })
    }
}

#[path = "browser_permission/intent.rs"]
mod intent;
pub use intent::is_browser_request_kind;
use intent::{choice_fits, local_intent};
