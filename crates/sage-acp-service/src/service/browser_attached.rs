use std::sync::Arc;

use sage_acp_protocol::contract::{SageAgentSessionId, SageChatId, SageProjectId};

pub(crate) use crate::error::BrowserTabQueryError;
use crate::service::{
    AcpService,
    browser_permission::{BrowserPermissionOwner, ServiceBrowserPermissionDecider},
};
use sage_browser::{
    AttachmentLease, BrowserCapability, BrowserCapabilityDispatch, BrowserCommand, BrowserFailure,
    BrowserPermissionGate, BrowserRequest, BrowserResult, DeveloperModePolicy, HAND_BACK_WAIT,
    PAUSE_POLL, PauseSignals, paused, run_with_pause,
};

pub trait BrowserSessionContext: Clone + Send + Sync + 'static {
    fn service(&self) -> &AcpService;
    fn settled_tab(&self, label: &str) -> Result<(String, u64), BrowserTabQueryError>;
    fn sleep_hidden_lane(&self, _lease: &AttachmentLease, _generation: u64) {}
    fn developer_policy(&self, _lease: &AttachmentLease) -> Option<Arc<dyn DeveloperModePolicy>> {
        None
    }
    fn audit_refused(&self, _request: &BrowserRequest, _failure: BrowserFailure) {}
}

pub trait AttachedTabFactory<C> {
    type Port<'a>: BrowserCapabilityDispatch
    where
        Self: 'a,
        C: 'a;

    fn port<'a>(&'a mut self, context: &'a C, lease: AttachmentLease) -> Self::Port<'a>;
}

pub struct AttachedSessionCapability<'a, C, F> {
    context: C,
    project: SageProjectId,
    chat: SageChatId,
    session: SageAgentSessionId,
    native: &'a mut F,
}

impl<'a, C, F> AttachedSessionCapability<'a, C, F> {
    pub fn new(
        context: C,
        project: SageProjectId,
        chat: SageChatId,
        session: SageAgentSessionId,
        native: &'a mut F,
    ) -> Self {
        Self {
            context,
            project,
            chat,
            session,
            native,
        }
    }
}

impl<C: BrowserSessionContext, F: AttachedTabFactory<C>> AttachedSessionCapability<'_, C, F> {
    fn perform_once(&mut self, request: &BrowserRequest) -> Result<BrowserResult, BrowserFailure> {
        let mut reached_gate = false;
        let outcome = self.perform_through_gate(request, &mut reached_gate);
        if let Err(failure) = outcome
            && !reached_gate
        {
            self.context.audit_refused(request, failure);
        }
        outcome
    }

    fn perform_through_gate(
        &mut self,
        request: &BrowserRequest,
        reached_gate: &mut bool,
    ) -> Result<BrowserResult, BrowserFailure> {
        if request.scope.session_id != self.session.as_str()
            || matches!(request.command, BrowserCommand::OpenTab { .. })
        {
            return Err(BrowserFailure::Denied);
        }
        let service = self.context.service();
        let lease = service
            .browser_attachment(&self.project, &self.chat)
            .filter(|lease| lease.tab_number == request.scope.tab_id)
            .or_else(|| {
                service.agent_browser_attachment(
                    &self.project,
                    &self.chat,
                    self.session.as_str(),
                    request.scope.tab_id,
                )
            })
            .ok_or(BrowserFailure::NoAttachment)?;
        if request.scope.tab_id != lease.tab_number {
            return Err(BrowserFailure::Denied);
        }
        let (url, revision) = self
            .context
            .settled_tab(&lease.tab_label)
            .map_err(|_| BrowserFailure::Denied)?;
        if url != lease.url || revision != lease.tab_revision {
            return Err(BrowserFailure::Denied);
        }
        let owner = service
            .current_browser_owner(&self.project, &self.chat, &self.session)
            .ok_or(BrowserFailure::Denied)?;
        let authority = lease
            .authority_for(&request.scope)
            .ok_or(if lease.user_controls() {
                BrowserFailure::UserControl
            } else {
                BrowserFailure::Denied
            })?;
        let native = self.native.port(&self.context, lease.clone());
        let _sleep = SleepHiddenLane {
            context: self.context.clone(),
            generation: lease.resource_generation(),
            lease: lease.clone(),
        };
        let developer = self.context.developer_policy(&lease);
        let label = lease.tab_label.clone();
        let decider = ServiceBrowserPermissionDecider {
            service,
            owner: owner.clone(),
            authority: authority.clone(),
            attachment: Some(lease),
        };
        let tab_context = self.context.clone();
        let _action = matches!(
            request.command,
            BrowserCommand::Act { .. }
                | BrowserCommand::Navigate { .. }
                | BrowserCommand::Cdp { .. }
        )
        .then(|| service.begin_browser_agent_action(&label));
        let mut gate = BrowserPermissionGate::new(native, decider, authority)
            .with_tab_revision_guard(move || {
                tab_context
                    .settled_tab(&label)
                    .is_ok_and(|(_, current)| current == revision)
            });
        if let Some(policy) = developer {
            gate = gate.with_developer_mode(policy);
        }
        *reached_gate = true;
        with_session_owner_guards(gate, self.context.clone(), owner).perform(request)
    }
}

struct SleepHiddenLane<C: BrowserSessionContext> {
    context: C,
    lease: AttachmentLease,
    generation: u64,
}

impl<C: BrowserSessionContext> Drop for SleepHiddenLane<C> {
    fn drop(&mut self) {
        self.context.sleep_hidden_lane(&self.lease, self.generation);
    }
}

impl<C: BrowserSessionContext, F: AttachedTabFactory<C>> BrowserCapability
    for AttachedSessionCapability<'_, C, F>
{
    fn perform(&mut self, request: &BrowserRequest) -> Result<BrowserResult, BrowserFailure> {
        let context = self.context.clone();
        let (project, chat, session) = (
            self.project.clone(),
            self.chat.clone(),
            self.session.clone(),
        );
        with_pause(&context, &project, &chat, &session, request, || {
            self.perform_once(request)
        })
    }
}

pub fn with_pause<C: BrowserSessionContext>(
    context: &C,
    project: &SageProjectId,
    chat: &SageChatId,
    session: &SageAgentSessionId,
    request: &BrowserRequest,
    attempt: impl FnMut() -> Result<BrowserResult, BrowserFailure>,
) -> Result<BrowserResult, BrowserFailure> {
    let service = context.service();
    let owner = service.current_browser_owner(project, chat, session);
    let open_tab = matches!(request.command, BrowserCommand::OpenTab { .. });
    let label = format!("browser-{}", request.scope.tab_id);
    run_with_pause(
        attempt,
        |outcome| {
            let declined_by_take_over = !open_tab
                && service
                    .browser_agent_control(&label)
                    .is_some_and(|control| {
                        control.user_control
                            && &control.project_id == project
                            && &control.chat_id == chat
                    });
            paused(outcome, declined_by_take_over)
        },
        PauseSignals {
            user_holds: || service.browser_chat_under_user_control(project, chat),
            hand_backs: || service.browser_hand_back_generation(project, chat),
            owner_current: || {
                owner
                    .as_ref()
                    .is_some_and(|owner| service.browser_owner_precheck_matches(owner))
            },
        },
        HAND_BACK_WAIT,
        PAUSE_POLL,
    )
}

pub fn with_session_owner_guards<C: BrowserSessionContext, P, D>(
    gate: BrowserPermissionGate<P, D>,
    context: C,
    owner: BrowserPermissionOwner,
) -> BrowserPermissionGate<P, D> {
    let precheck_context = context.clone();
    let precheck_owner = owner.clone();
    gate.with_owner_guard(move || {
        precheck_context
            .service()
            .browser_owner_precheck_matches(&precheck_owner)
    })
    .with_owner_witness(move || context.service().browser_owner_witness_matches(&owner))
}

impl AcpService {
    pub fn sync_remote_browser_attach(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        tab_label: &str,
        url: &str,
        tab_revision: u64,
        user_control: bool,
    ) -> Result<(), crate::error::BrowserAttachmentError> {
        if let Some(existing) = self.browser_attachments.resolve(project, chat)
            && existing.tab_label == tab_label
        {
            if existing.url != url || existing.tab_revision != tab_revision {
                self.browser_attachments
                    .navigation_settled(tab_label, url, tab_revision);
            }
            if user_control != existing.user_controls() {
                if user_control {
                    let _ = self.browser_attachments.take_over(tab_label);
                } else {
                    let _ = self.browser_attachments.hand_back(tab_label);
                }
            }
            return Ok(());
        }
        self.browser_attachments.attach(
            project.clone(),
            chat.clone(),
            tab_label,
            url,
            tab_revision,
        )?;
        if user_control {
            let _ = self.browser_attachments.take_over(tab_label);
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors RemoteBrowserTabState lease fields"
    )]
    pub fn sync_remote_browser_agent_attach(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session_id: &str,
        tab_label: &str,
        url: &str,
        tab_revision: u64,
        user_control: bool,
    ) -> Result<(), crate::error::BrowserAttachmentError> {
        let tab_number = tab_label
            .strip_prefix("browser-")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        if let Some(existing) = self
            .browser_attachments
            .agent_resolve(project, chat, session_id, tab_number)
            && existing.tab_label == tab_label
        {
            if existing.url != url || existing.tab_revision != tab_revision {
                self.browser_attachments
                    .navigation_settled(tab_label, url, tab_revision);
            }
            if user_control != existing.user_controls() {
                if user_control {
                    let _ = self.browser_attachments.take_over(tab_label);
                } else {
                    let _ = self.browser_attachments.hand_back(tab_label);
                }
            }
            return Ok(());
        }
        self.browser_attachments.attach_agent(
            project.clone(),
            chat.clone(),
            session_id,
            tab_label,
            url,
            tab_revision,
        )?;
        if user_control {
            let _ = self.browser_attachments.take_over(tab_label);
        }
        Ok(())
    }

    pub fn sync_remote_browser_detach(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        tab_label: &str,
    ) {
        let _ = self.browser_attachments.detach(project, chat);
        self.browser_attachments.revoke_tab(tab_label);
    }

    pub fn sync_remote_browser_take_over(&self, tab_label: &str) -> bool {
        self.browser_attachments.take_over(tab_label)
    }

    pub fn sync_remote_browser_hand_back(&self, tab_label: &str) -> bool {
        self.browser_attachments.hand_back(tab_label)
    }

    pub fn sync_remote_browser_closed(&self, tab_label: &str) {
        self.browser_attachments.revoke_tab(tab_label);
    }

    pub fn sync_remote_browser_navigated(&self, tab_label: &str, url: &str, tab_revision: u64) {
        self.browser_attachments
            .navigation_settled(tab_label, url, tab_revision);
    }

    pub fn agent_latest_browser_attachment(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session_id: &str,
    ) -> Option<AttachmentLease> {
        self.browser_attachments
            .agent_latest(project, chat, session_id)
    }

    pub fn browser_attachment_for_tab(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session_id: &str,
        tab_number: u64,
    ) -> Option<AttachmentLease> {
        self.browser_attachment(project, chat)
            .filter(|lease| lease.tab_number == tab_number)
            .or_else(|| self.agent_browser_attachment(project, chat, session_id, tab_number))
    }
}
