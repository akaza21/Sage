//! Remote-agent Browser MCP capability bridge and wire request translation.

use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::{
    AcpService, AttachedSessionCapability, AttachedTabFactory, BrowserPermissionOwner,
    BrowserSessionContext, BrowserTabQueryError, ServiceBrowserPermissionDecider,
    with_session_owner_guards,
};
use sage_browser::{
    BrowserAuthority, BrowserCapability, BrowserCapabilityDispatch, BrowserCommand,
    BrowserDispatchPermit, BrowserFailure, BrowserPermissionGate, BrowserRequest, BrowserResult,
    PendingBrowserResult,
};
use sage_host_protocol::event::{BrowserCommandOwner, HostEvent};
use sage_host_protocol::rpc::RemoteBrowserTabState;
use tokio::sync::oneshot;

use crate::external_url::validate_external_url;
use crate::local_engine::{PendingBrowserCall, RemoteBrowserState};
use crate::resync::from_wire_browser_result;

const BROWSER_CALL_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_IN_FLIGHT_BROWSER_CALLS: usize = 16;

#[derive(Clone)]
pub(crate) struct HeadlessHostHandle {
    pub(crate) service: Arc<AcpService>,
    pub(crate) tokio: tokio::runtime::Handle,
    pub(crate) emit: Arc<dyn Fn(HostEvent) + Send + Sync>,
    pub(crate) remote_browser: Arc<RemoteBrowserState>,
}

impl BrowserSessionContext for HeadlessHostHandle {
    fn service(&self) -> &AcpService {
        &self.service
    }

    fn settled_tab(&self, label: &str) -> Result<(String, u64), BrowserTabQueryError> {
        self.remote_browser.settled_tab(label)
    }
}

pub(crate) struct RemoteBrowserBridge {
    pub(crate) host: Arc<HeadlessHostHandle>,
    pub(crate) owner: RuntimeOwner,
    pub(crate) open_tab_authority: Option<(String, BrowserAuthority)>,
}

impl BrowserCapability for RemoteBrowserBridge {
    fn attached_tab_id(&self) -> Option<u64> {
        let (svc, o) = (&self.host.service, &self.owner);
        svc.browser_attachment(&o.project_id, &o.chat_id)
            .or_else(|| {
                svc.agent_latest_browser_attachment(
                    &o.project_id,
                    &o.chat_id,
                    o.session_id.as_str(),
                )
            })
            .map(|lease| lease.tab_number)
    }

    fn perform(&mut self, request: &BrowserRequest) -> Result<BrowserResult, BrowserFailure> {
        if request.scope.session_id.is_empty()
            || (request.scope.tab_id == 0)
                != matches!(request.command, BrowserCommand::OpenTab { .. })
        {
            return Err(BrowserFailure::InvalidRequest);
        }
        if let BrowserCommand::OpenTab { url } | BrowserCommand::Navigate { url } = &request.command
        {
            validate_external_url(url).map_err(|_| BrowserFailure::InvalidRequest)?;
        }
        let (svc, o) = (&self.host.service, &self.owner);
        let owner = svc
            .current_browser_owner(&o.project_id, &o.chat_id, &o.session_id)
            .ok_or(BrowserFailure::Denied)?;
        self.host.remote_browser.resolve_owner_client(
            &owner.owner.project_id,
            &owner.owner.chat_id,
            request.scope.tab_id,
        )?;
        if let BrowserCommand::OpenTab { url } = &request.command {
            let authority = match &self.open_tab_authority {
                Some((prev_url, auth)) if prev_url == url => auth.clone(),
                _ => {
                    let auth = BrowserAuthority::attached(request.scope.clone(), url, 1)?;
                    self.open_tab_authority = Some((url.clone(), auth.clone()));
                    auth
                }
            };
            let decider = ServiceBrowserPermissionDecider {
                service: svc,
                owner: owner.clone(),
                authority: authority.clone(),
                attachment: None,
            };
            let port = RemoteDispatchPort {
                host: Arc::clone(&self.host),
                perm_owner: owner.clone(),
            };
            let gate = BrowserPermissionGate::new(port, decider, authority);
            return with_session_owner_guards(gate, (*self.host).clone(), owner).perform(request);
        }
        let mut factory = RemoteTabFactory { perm_owner: owner };
        AttachedSessionCapability::new(
            (*self.host).clone(),
            o.project_id.clone(),
            o.chat_id.clone(),
            o.session_id.clone(),
            &mut factory,
        )
        .perform(request)
    }
}

struct RemoteTabFactory {
    perm_owner: BrowserPermissionOwner,
}

impl AttachedTabFactory<HeadlessHostHandle> for RemoteTabFactory {
    type Port<'a> = RemoteDispatchPort;

    fn port<'a>(
        &'a mut self,
        context: &'a HeadlessHostHandle,
        _lease: sage_browser::AttachmentLease,
    ) -> Self::Port<'a> {
        RemoteDispatchPort {
            host: Arc::new(context.clone()),
            perm_owner: self.perm_owner.clone(),
        }
    }
}

struct RemoteDispatchPort {
    host: Arc<HeadlessHostHandle>,
    perm_owner: BrowserPermissionOwner,
}

impl BrowserCapabilityDispatch for RemoteDispatchPort {
    fn dispatch(
        &mut self,
        request: &BrowserRequest,
        permit: BrowserDispatchPermit,
    ) -> Result<PendingBrowserResult, BrowserFailure> {
        let (host, owner, req) = (
            Arc::clone(&self.host),
            self.perm_owner.clone(),
            request.clone(),
        );
        Ok(Box::new(move || {
            if !permit.is_live() {
                return Err(BrowserFailure::Denied);
            }
            let rb = &host.remote_browser;
            let client_id = rb.resolve_owner_client(
                &owner.owner.project_id,
                &owner.owner.chat_id,
                req.scope.tab_id,
            )?;
            let (call_id, rx) = {
                let mut calls = rb.in_flight.lock().unwrap_or_else(PoisonError::into_inner);
                if calls.len() >= MAX_IN_FLIGHT_BROWSER_CALLS {
                    return Err(BrowserFailure::Capacity);
                }
                let call_id = rb.next_call_id.fetch_add(1, Ordering::AcqRel) + 1;
                let (tx, rx) = oneshot::channel();
                calls.insert(
                    call_id,
                    PendingBrowserCall {
                        owner_client_id: client_id.clone(),
                        tx,
                    },
                );
                (call_id, rx)
            };
            (host.emit)(HostEvent::BrowserMcpCommand {
                call_id,
                owner: BrowserCommandOwner {
                    client_id: client_id.clone(),
                    project_id: owner.owner.project_id.clone(),
                    chat_id: owner.owner.chat_id.clone(),
                    session_id: owner.owner.session_id.clone(),
                    turn_id: owner.turn_id.clone(),
                    runtime_epoch: owner.owner.runtime_epoch,
                },
                command: to_wire_browser_request(&req),
            });
            let (wire_res, lease_sync) = host
                .tokio
                .block_on(async { tokio::time::timeout(BROWSER_CALL_TIMEOUT, rx).await })
                .map_err(|_| {
                    rb.in_flight
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&call_id);
                    BrowserFailure::OutcomeUnknown
                })?
                .map_err(|_| BrowserFailure::OutcomeUnknown)??;
            let result = from_wire_browser_result(wire_res)?;
            sync_completed_browser_lease(
                &host.service,
                rb,
                &owner,
                &client_id,
                &req,
                &result,
                lease_sync,
            );
            Ok(result)
        }))
    }
}

fn to_wire_browser_request(req: &BrowserRequest) -> sage_host_protocol::event::HostBrowserRequest {
    use sage_browser::{BrowserAction as BA, BrowserCommand as BC, WaitCondition as WC};
    use sage_host_protocol::event::{
        HostBrowserAction as HA, HostBrowserCommand as HC, HostBrowserFillValue,
        HostBrowserRequest, HostBrowserScope, HostViewportRegion, HostWaitCondition as HW,
    };
    let tok = |h: &sage_browser::ElementHandle| h.token().to_owned();
    let to_region = |r: sage_browser::ViewportRegion| HostViewportRegion {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    };
    let command = match &req.command {
        BC::OpenTab { url } => HC::OpenTab { url: url.clone() },
        BC::Navigate { url } => HC::Navigate { url: url.clone() },
        BC::SnapshotPage {} => HC::SnapshotPage {},
        BC::Act { action } => HC::Act {
            action: match action {
                BA::Click { handle } => HA::Click {
                    handle: tok(handle),
                },
                BA::Fill { handle, value } => HA::Fill {
                    handle: tok(handle),
                    value: HostBrowserFillValue::new(value.expose().to_owned()),
                },
                BA::Key { handle, key } => HA::Key {
                    handle: tok(handle),
                    key: key.clone(),
                },
                BA::Scroll {
                    handle,
                    delta_x,
                    delta_y,
                } => HA::Scroll {
                    handle: tok(handle),
                    delta_x: *delta_x,
                    delta_y: *delta_y,
                },
            },
        },
        BC::WaitFor {
            condition,
            timeout_ms,
        } => HC::WaitFor {
            condition: match condition {
                WC::Handle { handle } => HW::Handle {
                    handle: tok(handle),
                },
                WC::Text { text } => HW::Text { text: text.clone() },
            },
            timeout_ms: *timeout_ms,
        },
        BC::Screenshot { region } => HC::Screenshot {
            region: region.map(to_region),
        },
        BC::ReadConsole { cursor, limit } => HC::ReadConsole {
            cursor: *cursor,
            limit: *limit,
        },
        BC::ReadNetwork { cursor, limit } => HC::ReadNetwork {
            cursor: *cursor,
            limit: *limit,
        },
        BC::Cdp { method, params } => HC::Cdp {
            method: method.clone(),
            params: params.clone(),
        },
    };
    let scope = HostBrowserScope {
        session_id: req.scope.session_id.clone(),
        tab_id: req.scope.tab_id,
    };
    HostBrowserRequest { scope, command }
}

fn sync_completed_browser_lease(
    service: &AcpService,
    remote_browser: &RemoteBrowserState,
    perm_owner: &BrowserPermissionOwner,
    client_id: &str,
    req: &BrowserRequest,
    result: &BrowserResult,
    lease_sync: Option<RemoteBrowserTabState>,
) {
    if let Some(mut state) = lease_sync {
        if state.owner_client_id.is_none() {
            state.owner_client_id = Some(client_id.to_owned());
        }
        let is_user_attached = !matches!(req.command, BrowserCommand::OpenTab { .. })
            && service
                .browser_attachment(&state.project_id, &state.chat_id)
                .is_some_and(|l| l.tab_label == state.tab_label);
        if is_user_attached {
            let _ = service.sync_remote_browser_attach(
                &state.project_id,
                &state.chat_id,
                &state.tab_label,
                &state.url,
                state.tab_revision,
                state.user_control,
            );
        } else {
            let _ = service.sync_remote_browser_agent_attach(
                &state.project_id,
                &state.chat_id,
                perm_owner.owner.session_id.as_str(),
                &state.tab_label,
                &state.url,
                state.tab_revision,
                state.user_control,
            );
        }
        remote_browser.upsert_tab(state);
    } else if let (BrowserCommand::OpenTab { url }, BrowserResult::OpenTab { tab_id }) =
        (&req.command, result)
    {
        let label = format!("browser-{tab_id}");
        let _ = service.sync_remote_browser_agent_attach(
            &perm_owner.owner.project_id,
            &perm_owner.owner.chat_id,
            perm_owner.owner.session_id.as_str(),
            &label,
            url,
            1,
            false,
        );
        remote_browser.upsert_tab(RemoteBrowserTabState {
            project_id: perm_owner.owner.project_id.clone(),
            chat_id: perm_owner.owner.chat_id.clone(),
            tab_id: *tab_id,
            tab_label: label,
            url: url.clone(),
            tab_revision: 1,
            user_control: false,
            owner_client_id: Some(client_id.to_owned()),
        });
    }
}
