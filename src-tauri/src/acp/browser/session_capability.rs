pub(crate) use sage_acp_service::browser::attached::{self, with_session_owner_guards};
use tauri::{AppHandle, Emitter, Manager};
mod developer;
#[cfg(test)]
pub(crate) use developer::LeaseDeveloperPolicy;
mod open_tab_commit;
mod pinned_app;
mod tab;

use crate::{
    acp::{
        browser::{
            BrowserCapability, BrowserFailure, BrowserRequest, BrowserResult,
            attachment::{AttachmentLease, MAX_AGENT_TABS_PER_SESSION},
            permission::{
                BrowserAuthority, BrowserCapabilityDispatch, BrowserDispatchPermit,
                BrowserPermissionGate, PendingBrowserResult,
            },
        },
        service::browser_permission::{BrowserPermissionOwner, ServiceBrowserPermissionDecider},
    },
    browser::{
        BrowserState,
        devtools::{NativeDevtools, lanes::AttachmentLanes},
    },
    state::AppState,
};
use sage_acp_protocol::contract::{SageAgentSessionId, SageChatId, SageProjectId};

pub(crate) struct SessionBrowserCapability {
    app: AppHandle,
    project_id: SageProjectId,
    chat_id: SageChatId,
    session_id: SageAgentSessionId,
    native: AttachmentLanes<NativeDevtools>,
}

struct OpenTabPort {
    app: AppHandle,
    owner: BrowserPermissionOwner,
}

impl BrowserCapabilityDispatch for OpenTabPort {
    fn dispatch(
        &mut self,
        request: &BrowserRequest,
        permit: BrowserDispatchPermit,
    ) -> Result<PendingBrowserResult, BrowserFailure> {
        let crate::acp::browser::BrowserCommand::OpenTab { url } = &request.command else {
            return Err(BrowserFailure::InvalidRequest);
        };
        let app = self.app.clone();
        let owner = self.owner.clone();
        let url = url.clone();
        Ok(Box::new(move || {
            let service = &app.state::<AppState>().acp;
            if !service.browser_owner_precheck_matches(&owner) {
                return Err(BrowserFailure::Denied);
            }
            let user_controls =
                || service.browser_chat_under_user_control(&owner.project_id, &owner.chat_id);
            permit.with_live_lock(|| {
                if !service.browser_owner_witness_matches(&owner) {
                    return Err(BrowserFailure::Denied);
                }
                if user_controls() {
                    return Err(BrowserFailure::UserControl);
                }
                permit.mark_issued();
                Ok(())
            })?;
            let browser = app.state::<BrowserState>();
            let label = tauri::async_runtime::block_on(
                crate::browser::lifecycle::open_agent_browser_tab(
                    app.clone(),
                    browser,
                    url.clone(),
                ),
            )
            .map_err(|error| {
                if error == "browser tab limit reached" || error == "browser tab labels exhausted" {
                    BrowserFailure::Capacity
                } else {
                    BrowserFailure::Unavailable
                }
            })?;
            let settled = (0..400).find_map(|_| {
                if !permit.is_live() {
                    return None;
                }
                let result = app.state::<BrowserState>().settled_tab(&label).ok();
                if result.is_none() {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                result
            });
            let close = || {
                tauri::async_runtime::block_on(crate::browser::lifecycle::browser_close(
                    app.clone(),
                    app.state::<BrowserState>(),
                    label.clone(),
                ))
                .map_err(|_| BrowserFailure::OutcomeUnknown)
            };
            let (actual_url, revision) = match settled {
                Some(value) => value,
                None => {
                    close()?;
                    return Err(permit.revoked_failure());
                }
            };
            let Some(tab_id) = label
                .strip_prefix("browser-")
                .and_then(|value| value.parse::<u64>().ok())
            else {
                close()?;
                return Err(BrowserFailure::Unavailable);
            };
            let service = &app.state::<AppState>().acp;
            open_tab_commit::complete_opened_tab(
                || {
                    let owner_current = permit.is_live()
                        && service
                            .current_browser_owner(
                                &owner.project_id,
                                &owner.chat_id,
                                &owner.session_id,
                            )
                            .is_some_and(|current| {
                                current.turn_id == owner.turn_id
                                    && current.runtime_epoch == owner.runtime_epoch
                                    && current.binding_digest == owner.binding_digest
                            });
                    if !owner_current || user_controls() {
                        Err(BrowserFailure::Denied)
                    } else {
                        Ok(())
                    }
                },
                || {
                    if service.agent_browser_count(
                        &owner.project_id,
                        &owner.chat_id,
                        owner.session_id.as_str(),
                    ) >= MAX_AGENT_TABS_PER_SESSION
                    {
                        return Err(BrowserFailure::Capacity);
                    }
                    service
                        .attach_agent_browser_tab(&owner, &label, &actual_url, revision)
                        .map_err(|_| BrowserFailure::Denied)
                },
                || {
                    service.detach_agent_browser_tab(
                        &owner.project_id,
                        &owner.chat_id,
                        owner.session_id.as_str(),
                        tab_id,
                    );
                },
                || {
                    service.retire_agent_browser_tab(
                        &owner.project_id,
                        &owner.chat_id,
                        owner.session_id.as_str(),
                        tab_id,
                    );
                },
                || {
                    let event = serde_json::json!({"projectId":owner.project_id.as_str(),"chatId":owner.chat_id.as_str(),"tabId":label,"url":actual_url});
                    app.emit_to("main", "browser:agent-opened", event)
                        .map_err(|_| BrowserFailure::Unavailable)
                },
                close,
            )?;
            Ok(BrowserResult::OpenTab { tab_id })
        }))
    }
}

impl SessionBrowserCapability {
    pub(crate) fn new(
        app: AppHandle,
        project_id: SageProjectId,
        chat_id: SageChatId,
        session_id: SageAgentSessionId,
    ) -> Self {
        Self {
            app,
            project_id,
            chat_id,
            session_id,
            native: AttachmentLanes::default(),
        }
    }

    fn perform_once(&mut self, request: &BrowserRequest) -> Result<BrowserResult, BrowserFailure> {
        if request.scope.session_id != self.session_id.as_str() {
            return Err(BrowserFailure::Denied);
        }
        let app_state = self.app.state::<AppState>();
        if let crate::acp::browser::BrowserCommand::OpenTab { url } = &request.command {
            if app_state
                .acp
                .browser_chat_under_user_control(&self.project_id, &self.chat_id)
            {
                return Err(BrowserFailure::UserControl);
            }
            if app_state.acp.agent_browser_count(
                &self.project_id,
                &self.chat_id,
                self.session_id.as_str(),
            ) >= MAX_AGENT_TABS_PER_SESSION
            {
                return Err(BrowserFailure::Capacity);
            }
            let owner = app_state
                .acp
                .current_browser_owner(&self.project_id, &self.chat_id, &self.session_id)
                .ok_or(BrowserFailure::Denied)?;
            let authority = BrowserAuthority::attached(request.scope.clone(), url, 1)?;
            let decider = ServiceBrowserPermissionDecider {
                service: &app_state.acp,
                owner: owner.clone(),
                authority: authority.clone(),
                attachment: None,
            };
            let port = OpenTabPort {
                app: self.app.clone(),
                owner,
            };
            return BrowserPermissionGate::new(port, decider, authority).perform(request);
        }
        Err(BrowserFailure::InvalidRequest)
    }
}

impl BrowserCapability for SessionBrowserCapability {
    fn attached_tab_id(&self) -> Option<u64> {
        let service = &self.app.state::<AppState>().acp;
        service.current_browser_owner(&self.project_id, &self.chat_id, &self.session_id)?;
        service
            .latest_agent_browser_attachment(
                &self.project_id,
                &self.chat_id,
                self.session_id.as_str(),
            )
            .map(|lease| lease.tab_number)
            .or_else(|| {
                service
                    .browser_attachment(&self.project_id, &self.chat_id)
                    .map(|lease| lease.tab_number)
            })
    }

    fn list_surfaces(
        &self,
        include_chat_tabs: bool,
        include_pinned_apps: bool,
    ) -> Result<serde_json::Value, BrowserFailure> {
        pinned_app::list_surfaces(self, include_chat_tabs, include_pinned_apps)
    }

    fn perform_pinned_app(
        &mut self,
        app_id: &str,
        command: &crate::acp::browser::BrowserCommand,
    ) -> Result<BrowserResult, crate::acp::browser::PinnedAppCallError> {
        pinned_app::perform_pinned_app(self, app_id, command)
    }

    fn refused(&mut self, request: &BrowserRequest, failure: BrowserFailure) {
        developer::audit_refused(&self.app.state::<AppState>().settings, request, failure);
    }

    fn perform(&mut self, request: &BrowserRequest) -> Result<BrowserResult, BrowserFailure> {
        let app = self.app.clone();
        let (project, chat, session) = (
            self.project_id.clone(),
            self.chat_id.clone(),
            self.session_id.clone(),
        );
        let open_tab = matches!(
            request.command,
            crate::acp::browser::BrowserCommand::OpenTab { .. }
        );
        if !open_tab {
            return attached::AttachedSessionCapability::new(
                AppSessionContext(app),
                project,
                chat,
                session,
                &mut self.native,
            )
            .perform(request);
        }
        attached::with_pause(
            &AppSessionContext(app),
            &project,
            &chat,
            &session,
            request,
            || self.perform_once(request),
        )
    }
}

#[derive(Clone)]
pub(crate) struct AppSessionContext(pub(crate) AppHandle);

impl attached::BrowserSessionContext for AppSessionContext {
    fn sleep_hidden_lane(&self, lease: &AttachmentLease, generation: u64) {
        if self
            .0
            .state::<BrowserState>()
            .tab_is_sleeping(&lease.tab_label)
        {
            lease.sleep_diagnostics(Some(generation));
        }
    }

    fn service(&self) -> &crate::acp::service::AcpService {
        &self.0.state::<AppState>().inner().acp
    }

    fn developer_policy(
        &self,
        lease: &AttachmentLease,
    ) -> Option<std::sync::Arc<dyn crate::acp::browser::developer::DeveloperModePolicy>> {
        Some(developer::LeaseDeveloperPolicy::new(
            lease.clone(),
            self.0.state::<AppState>().settings.clone(),
        ))
    }

    fn audit_refused(&self, request: &BrowserRequest, failure: BrowserFailure) {
        developer::audit_refused(&self.0.state::<AppState>().settings, request, failure);
    }

    fn settled_tab(&self, label: &str) -> Result<(String, u64), String> {
        self.0.state::<BrowserState>().settled_tab(label)
    }
}
