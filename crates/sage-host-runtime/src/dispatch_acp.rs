//! ACP turn/session/permission wire dispatch helpers.

use std::sync::PoisonError;
use std::sync::atomic::AtomicBool;

use sage_acp_runtime::HostError;
use sage_acp_service::{AcpService, BrowserPermissionOwner};
use sage_browser::{BrowserCommand, BrowserPermissionChoice, BrowserRequest, BrowserResult};
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, HostRpcError, RemoteBrowserTabState, WireBrowserPermissionChoice,
};

use crate::acp_ops::SendPromptRequest;
use crate::engine_state_types::BoundedIntentLedger;
use crate::local_engine::{LocalHostEngine, RemoteBrowserState, map_app_error};

struct IntentReservationGuard<'a> {
    ledger: &'a std::sync::Mutex<BoundedIntentLedger>,
    intent_id: Option<String>,
}

impl Drop for IntentReservationGuard<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.intent_id.take() {
            self.ledger
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .release_in_flight(&id);
        }
    }
}

impl LocalHostEngine {
    pub(crate) async fn handle_acp_wire(
        &self,
        client_id: &str,
        req: HostRequest,
    ) -> Result<HostResponse, HostRpcError> {
        match req {
            HostRequest::SendPrompt {
                client_intent_id,
                project_id,
                chat_id,
                binding_id,
                model_id,
                effort,
                access_mode,
                prompt_text,
                staged_attachment_ids,
            } => {
                self.inner
                    .remote_browser
                    .note_client_activity(client_id, Some((&project_id, &chat_id)));
                let reserved = self
                    .inner
                    .client_intents
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .try_reserve(client_intent_id.as_str());
                if !reserved {
                    return Ok(HostResponse::TurnDispatched {
                        client_intent_id,
                        already_recorded: true,
                    });
                }
                let mut reservation = IntentReservationGuard {
                    ledger: &self.inner.client_intents,
                    intent_id: Some(client_intent_id.as_str().to_owned()),
                };
                if turn_has_client_intent(self, &project_id, &chat_id, &client_intent_id) {
                    if let Some(id) = reservation.intent_id.take() {
                        self.inner
                            .client_intents
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .commit(id, project_id, chat_id);
                    }
                    return Ok(HostResponse::TurnDispatched {
                        client_intent_id,
                        already_recorded: true,
                    });
                }
                let images = {
                    let mut staged = self
                        .inner
                        .staged_uploads
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    staged.take_staged(&staged_attachment_ids)
                };
                let req = SendPromptRequest {
                    project_id: project_id.clone(),
                    chat_id: chat_id.clone(),
                    binding_id,
                    model_id,
                    effort,
                    access_mode,
                    prompt_text,
                    images,
                };
                let cancelled = AtomicBool::new(false);
                self.send_prompt_with_intent(&req, Some(client_intent_id.clone()), &cancelled)
                    .await
                    .map_err(map_app_error)?;
                if let Some(id) = reservation.intent_id.take() {
                    self.inner
                        .client_intents
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .commit(id, project_id, chat_id);
                }
                Ok(HostResponse::TurnDispatched {
                    client_intent_id,
                    already_recorded: false,
                })
            }
            HostRequest::SteerTurn {
                project_id,
                chat_id,
                session_id,
                turn_id,
                binding_id,
                queue_id,
                prompt_text,
                staged_attachment_ids,
                plans_under,
            } => {
                self.inner
                    .remote_browser
                    .note_client_activity(client_id, Some((&project_id, &chat_id)));
                let images = self
                    .inner
                    .staged_uploads
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take_staged(&staged_attachment_ids);
                let req = crate::acp_ops::SteerTurnRequest {
                    project_id,
                    chat_id,
                    session_id,
                    turn_id,
                    binding_id,
                    queue_id,
                    prompt_text,
                    images,
                    plans_under,
                };
                self.steer_turn_with_id(&req, None).map_err(map_app_error)?;
                Ok(HostResponse::Ack)
            }
            HostRequest::CancelTurn {
                project_id,
                chat_id,
                session_id,
                turn_id,
                binding_id,
            } => {
                if self.cancel_pending_send(&chat_id) {
                    return Ok(HostResponse::Ack);
                }
                if let (Some(sid), Some(tid), Some(bid)) = (session_id, turn_id, binding_id) {
                    self.cancel_turn(&project_id, &chat_id, &sid, &tid, &bid)
                        .map_err(map_app_error)?;
                } else if let Some((sid, tid, bid)) = self.open_turn(&project_id, &chat_id) {
                    self.cancel_turn(&project_id, &chat_id, &sid, &tid, &bid)
                        .map_err(map_app_error)?;
                }
                Ok(HostResponse::Ack)
            }
            HostRequest::ForkChat {
                project_id,
                chat_id,
                through_turn_id,
            } => {
                let turn_id = through_turn_id.ok_or_else(|| HostRpcError::InvalidRequest {
                    message: "through_turn_id is required to fork chat".into(),
                })?;
                let child = self
                    .fork_chat_from_turn_async(&project_id, &chat_id, &turn_id)
                    .await
                    .map_err(map_app_error)?;
                Ok(HostResponse::ChatId { chat_id: child })
            }
            HostRequest::RewindChat {
                project_id,
                chat_id,
                target_turn_id,
            } => {
                let page = self
                    .load_chat_page(&project_id, &chat_id)
                    .map_err(map_app_error)?;
                let sid = page
                    .current_session_id
                    .as_ref()
                    .map(|s| s.as_str().to_owned())
                    .ok_or_else(|| HostRpcError::NotFound {
                        message: "chat has no active session to rewind".into(),
                    })?;
                self.rewind_chat_to_turn_async(&project_id, &chat_id, &sid, &target_turn_id, false)
                    .await
                    .map_err(map_app_error)?;
                Ok(HostResponse::Ack)
            }
            HostRequest::ListOpenRequests => {
                Ok(HostResponse::OpenRequests(self.list_open_requests_wire()?))
            }
            HostRequest::ResolvePermission {
                project_id,
                chat_id,
                session_id,
                turn_id,
                runtime_epoch,
                request_id,
                expected_revision,
                decision,
            } => {
                let already_resolved = self.resolve_permission_wire(
                    project_id,
                    chat_id,
                    session_id,
                    turn_id,
                    runtime_epoch,
                    request_id.clone(),
                    expected_revision,
                    decision,
                )?;
                Ok(HostResponse::PermissionResolved {
                    request_id,
                    already_resolved,
                })
            }
            HostRequest::ResolveBrowserPermission {
                project_id,
                chat_id,
                session_id,
                turn_id,
                runtime_epoch,
                request_id,
                choice,
            } => {
                let binding_digest = self
                    .acp()
                    .current_browser_owner(&project_id, &chat_id, &session_id)
                    .map(|o| o.binding_digest)
                    .unwrap_or_default();
                let owner = BrowserPermissionOwner {
                    project_id,
                    chat_id,
                    session_id,
                    turn_id,
                    runtime_epoch,
                    binding_digest,
                };
                let choice = match choice {
                    WireBrowserPermissionChoice::AllowOnce => BrowserPermissionChoice::AllowOnce,
                    WireBrowserPermissionChoice::AllowForOriginSession => {
                        BrowserPermissionChoice::AllowForOriginSession
                    }
                    WireBrowserPermissionChoice::AllowDeveloperMode => {
                        BrowserPermissionChoice::AllowDeveloperMode
                    }
                    WireBrowserPermissionChoice::Deny => BrowserPermissionChoice::Deny,
                };
                match self.acp().resolve_browser_permission_decision(
                    owner,
                    request_id.clone(),
                    choice,
                ) {
                    Ok(_) => {
                        self.emit(HostEvent::OpenRequestsChanged);
                        Ok(HostResponse::PermissionResolved {
                            request_id,
                            already_resolved: false,
                        })
                    }
                    Err(HostError::Intent) => Err(HostRpcError::NotFound {
                        message: "pending browser permission request not found".into(),
                    }),
                    Err(err) => Err(HostRpcError::Conflict {
                        message: format!("browser permission resolution failed: {err:?}"),
                    }),
                }
            }
            HostRequest::BrowserMcpReply {
                call_id,
                outcome,
                lease_sync,
            } => {
                self.complete_browser_mcp_reply(client_id, call_id, outcome, lease_sync)?;
                Ok(HostResponse::Ack)
            }
            HostRequest::BrowserTabSync {
                project_id,
                chat_id,
                event,
            } => {
                self.apply_browser_tab_sync(client_id, &project_id, &chat_id, event)?;
                Ok(HostResponse::Ack)
            }
            _ => Err(HostRpcError::Unsupported {
                message: "unexpected ACP wire request".into(),
            }),
        }
    }
}

fn turn_has_client_intent(
    engine: &LocalHostEngine,
    project_id: &str,
    chat_id: &str,
    client_intent_id: &sage_acp_protocol::contract::ClientIntentId,
) -> bool {
    let Ok(page) = engine.load_chat_page(project_id, chat_id) else {
        return false;
    };
    page.turns.as_slice().iter().any(|turn| {
        sage_acp_store::turn_client_intent_id(
            engine.database(),
            turn.session_id.as_str(),
            turn.id.as_str(),
        )
        .ok()
        .flatten()
        .as_deref()
            == Some(client_intent_id.as_str())
    })
}

pub(crate) fn sync_completed_browser_lease(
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
                perm_owner.session_id.as_str(),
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
            &perm_owner.project_id,
            &perm_owner.chat_id,
            perm_owner.session_id.as_str(),
            &label,
            url,
            1,
            false,
        );
        remote_browser.upsert_tab(RemoteBrowserTabState {
            project_id: perm_owner.project_id.clone(),
            chat_id: perm_owner.chat_id.clone(),
            tab_id: *tab_id,
            tab_label: label,
            url: url.clone(),
            tab_revision: 1,
            user_control: false,
            owner_client_id: Some(client_id.to_owned()),
        });
    }
}
