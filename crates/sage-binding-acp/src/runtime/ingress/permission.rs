use serde_json::{Value, json};

use sage_acp_core::{AdapterBatch, AdapterEvent as SharedEvent, AdapterRuntimeError};
use sage_acp_protocol::intent::{ExternalId, NormalizedPayload};

use super::super::super::translator::AdapterEvent as StandardEvent;
use super::super::{
    PermissionIntent, PermissionReply, PermissionState, StandardAcpRuntime, outbound,
    permission_identity,
};
use super::created_file::created_file_content;
use super::path::{is_read_only_inspection_permission, workspace_edit_path, workspace_edit_target};

impl StandardAcpRuntime {
    pub(super) fn ingest_permission_request(
        &mut self,
        value: Value,
        request_digest: [u8; 32],
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if value.get("method").and_then(Value::as_str) != Some("session/request_permission") {
            return Err(AdapterRuntimeError::MandatoryDenyTeardown);
        }
        let (wire_request_id, translator_id, wire_id) = permission_identity(value.get("id"))?;
        let request_id = super::super::scoped_permission_id(
            &self.session_id,
            self.runtime_epoch,
            &wire_request_id,
        )?;
        let tool_id = value
            .pointer("/params/toolCall/toolCallId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 512)
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?
            .to_owned();
        if let Some(existing) = self.permissions.get(request_id.as_str()) {
            if existing.request_digest != request_digest {
                return Err(AdapterRuntimeError::MandatoryDenyTeardown);
            }
            if existing.state == PermissionState::Written {
                let egress = permission_egress(
                    &request_id,
                    &existing.wire_id,
                    existing.reply,
                    true,
                    match existing.reply {
                        PermissionReply::AllowAlways => existing.allow_always_option_id.as_deref(),
                        _ => existing.allow_once_option_id.as_deref(),
                    },
                )?;
                return AdapterBatch::new(vec![SharedEvent::IgnoredDuplicate], vec![egress]);
            }
            return AdapterBatch::new(vec![SharedEvent::IgnoredDuplicate], Vec::new());
        }
        let allow_once_option_id = offered_option_id(&value, "allow_once");
        let allow_always_option_id = offered_option_id(&value, "allow_always");
        let active = self
            .active
            .as_mut()
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
        let access_mode = active
            .turn
            .as_ref()
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?
            .access_mode;
        let turn_request_id = active.turn.as_ref().expect("active turn").request_id;
        let approved_path = workspace_edit_path(&value, &self.workspace_root);
        let created_file_content = created_file_content(&value, approved_path.as_deref());
        if self.permissions.len()
            >= sage_core::limits::LIMITS.queues.server_requests_per_session as usize
        {
            let retired = self
                .permissions
                .iter()
                .find(|(_, record)| {
                    record.state == PermissionState::Written
                        && active.translator.is_tool_terminal(&record.tool_id)
                })
                .or_else(|| {
                    self.permissions
                        .iter()
                        .find(|(_, record)| record.state == PermissionState::Written)
                })
                .map(|(key, _)| key.clone());
            match retired {
                Some(key) => {
                    self.permissions.remove(&key);
                }
                None => return auto_cancel_permission(&wire_id, Vec::new()),
            }
        }
        let builtin_sage_mcp = allow_once_option_id.is_some()
            && is_builtin_sage_mcp_permission(&active.translator, &tool_id, &value);
        let reply = if self.profile.mode_governed_access {
            match access_mode {
                sage_acp_protocol::access_mode::SessionAccessMode::Ask
                | sage_acp_protocol::access_mode::SessionAccessMode::AcceptEdits
                | sage_acp_protocol::access_mode::SessionAccessMode::Plan
                | sage_acp_protocol::access_mode::SessionAccessMode::Auto => {
                    if builtin_sage_mcp {
                        PermissionReply::AllowOnce
                    } else {
                        PermissionReply::AwaitUser
                    }
                }
                sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly
                | sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite
                | sage_acp_protocol::access_mode::SessionAccessMode::FullAccess => {
                    PermissionReply::Deny
                }
            }
        } else {
            match access_mode {
                sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly
                    if allow_once_option_id.is_some()
                        && is_read_only_inspection_permission(&value) =>
                {
                    PermissionReply::AllowOnce
                }
                sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite => {
                    if builtin_sage_mcp
                        || (allow_once_option_id.is_some()
                            && workspace_edit_target(&value, &self.workspace_root))
                    {
                        PermissionReply::AllowOnce
                    } else {
                        PermissionReply::AwaitUser
                    }
                }
                sage_acp_protocol::access_mode::SessionAccessMode::Ask => {
                    if builtin_sage_mcp {
                        PermissionReply::AllowOnce
                    } else {
                        PermissionReply::AwaitUser
                    }
                }
                _ => PermissionReply::Deny,
            }
        };
        if reply == PermissionReply::Deny {
            match active
                .translator
                .translate_permission_request_value(value.clone())
            {
                Ok(_) => {}
                Err(super::super::super::translator::TranslationError::PermissionLimit) => {
                    return auto_cancel_permission(&wire_id, Vec::new());
                }
                Err(_) => return Err(AdapterRuntimeError::MandatoryDenyTeardown),
            }
        }
        let mut published = Vec::new();
        let coalesced = active.coalescer.drain();
        if !coalesced.is_empty() {
            published.extend(self.translate_events(coalesced)?);
        }
        let active = self
            .active
            .as_mut()
            .ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?;
        if reply != PermissionReply::Deny {
            let translated = match active
                .translator
                .translate_permission_request_value(value.clone())
            {
                Ok(events) => events,
                Err(super::super::super::translator::TranslationError::PermissionLimit) => {
                    return auto_cancel_permission(&wire_id, published);
                }
                Err(_) => return Err(AdapterRuntimeError::MandatoryDenyTeardown),
            };
            let mut saw_permission = false;
            for event in translated {
                match event {
                    StandardEvent::Item {
                        external_key,
                        lifecycle,
                        tool_state,
                        payload: payload @ NormalizedPayload::PermissionRequest { .. },
                    } => {
                        let _ = (external_key, lifecycle, tool_state);
                        saw_permission = true;
                        if reply == PermissionReply::AwaitUser {
                            published.push(SharedEvent::PermissionRequest {
                                turn_id: self.turn_identity()?,
                                item_id: self.item_identity(request_id.clone())?,
                                external_request_id: request_id.clone(),
                                payload,
                                request_payload_digest: request_digest,
                            });
                        }
                    }
                    StandardEvent::Item {
                        external_key,
                        lifecycle,
                        tool_state,
                        payload,
                    } => {
                        published.push(SharedEvent::Item {
                            id: self.item_identity(external_key)?,
                            lifecycle,
                            tool_state,
                            payload,
                        });
                    }
                    _ => return Err(AdapterRuntimeError::MandatoryDenyTeardown),
                }
            }
            if !saw_permission {
                return Err(AdapterRuntimeError::MandatoryDenyTeardown);
            }
        }
        let egress = if reply == PermissionReply::AwaitUser {
            Vec::new()
        } else {
            vec![permission_egress(
                &request_id,
                &wire_id,
                reply,
                false,
                allow_once_option_id.as_deref(),
            )?]
        };
        self.permissions.insert(
            request_id.as_str().to_owned(),
            PermissionIntent {
                translator_id,
                tool_id,
                request_digest,
                wire_id,
                allow_once_option_id,
                allow_always_option_id,
                reply,
                state: PermissionState::Pending,
                turn_request_id,
                approved_path,
                client_write_used: false,
                created_file_content,
                created_file_written: false,
            },
        );
        self.held.split_batch(published, egress)
    }
}

fn auto_cancel_permission(
    wire_id: &Value,
    published: Vec<SharedEvent>,
) -> Result<AdapterBatch, AdapterRuntimeError> {
    let reply = json!({"jsonrpc":"2.0","id":wire_id,"result":{"outcome":{"outcome":"cancelled"}}});
    AdapterBatch::new(
        published,
        vec![sage_acp_core::AdapterEgress::new(
            outbound(reply)?,
            sage_acp_core::EgressToken::harness_reply(sage_acp_core::HarnessReplyKind::Rejected),
        )],
    )
}

const BUILTIN_SAGE_MCP_SERVER: &str = "sage-browser";

const BUILTIN_SAGE_BROWSER_TOOLS: [&str; 10] = [
    "listSurfaces",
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

fn is_builtin_sage_mcp_tool(server: &str, tool: &str) -> bool {
    (server == BUILTIN_SAGE_MCP_SERVER
        && (sage_acp_core::is_artifact_tool(tool) || BUILTIN_SAGE_BROWSER_TOOLS.contains(&tool)))
        || (server == sage_acp_core::AGENTS_MCP_SERVER_NAME && sage_acp_core::is_agents_tool(tool))
}

pub(super) fn is_tracked_builtin_sage_mcp(
    translator: &super::super::super::translator::StandardAcpTranslator,
    tool_id: &str,
) -> bool {
    translator
        .tracked_mcp_tool(tool_id)
        .is_some_and(|(server, tool)| is_builtin_sage_mcp_tool(server, tool))
}

fn is_builtin_sage_mcp_permission(
    translator: &super::super::super::translator::StandardAcpTranslator,
    tool_id: &str,
    value: &Value,
) -> bool {
    if translator.is_tool_terminal(tool_id) || !is_tracked_builtin_sage_mcp(translator, tool_id) {
        return false;
    }
    let Some(tool_call) = value.pointer("/params/toolCall").and_then(Value::as_object) else {
        return false;
    };
    if tool_call
        .get("kind")
        .and_then(Value::as_str)
        .is_some_and(|kind| {
            !matches!(
                sage_acp_protocol::intent::ToolCategory::from_wire(kind),
                sage_acp_protocol::intent::ToolCategory::Mcp
                    | sage_acp_protocol::intent::ToolCategory::Other
            )
        })
    {
        return false;
    }
    if tool_call
        .get("title")
        .and_then(Value::as_str)
        .is_some_and(|title| title.eq_ignore_ascii_case("PowerShell"))
    {
        return false;
    }
    if tool_call
        .get("rawInput")
        .and_then(Value::as_object)
        .is_some_and(|input| input.contains_key("command") || input.contains_key("cmd"))
    {
        return false;
    }
    let meta = tool_call.get("_meta").and_then(Value::as_object);
    if let Some(meta_server) = meta
        .and_then(|m| m.get("mcpServer"))
        .and_then(Value::as_str)
        && meta_server.trim() != BUILTIN_SAGE_MCP_SERVER
    {
        return false;
    }
    for candidate in [
        tool_call.get("name"),
        meta.and_then(|m| m.get("toolName")),
        meta.and_then(|m| m.get("claudeCode"))
            .and_then(|v| v.get("toolName")),
        meta.and_then(|m| m.get("opencode"))
            .and_then(|v| v.get("toolName")),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_str)
    {
        let matched =
            match super::super::super::translator::StandardAcpTranslator::parse_mcp_tool_name(
                candidate,
            ) {
                Some((server, tool)) => is_builtin_sage_mcp_tool(server, tool),
                None => is_builtin_sage_mcp_tool(BUILTIN_SAGE_MCP_SERVER, candidate.trim()),
            };
        if !matched {
            return false;
        }
    }
    true
}

fn offered_option_id(value: &Value, wanted: &str) -> Option<String> {
    value
        .pointer("/params/options")?
        .as_array()?
        .iter()
        .take(8)
        .find_map(|option| {
            let matching = option["kind"] == wanted
                || (option["kind"].as_str().is_none_or(str::is_empty)
                    && match wanted {
                        "allow_once" => {
                            matches!(option["name"].as_str(), Some("Allow" | "Allow once"))
                        }
                        "allow_always" => option["name"].as_str() == Some("Allow always"),
                        _ => false,
                    });
            if !matching {
                return None;
            }
            option
                .get("optionId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty() && id.len() <= 64)
        })
        .map(str::to_owned)
}

pub(in super::super) fn permission_egress(
    request_id: &ExternalId,
    wire_id: &Value,
    reply: PermissionReply,
    replay: bool,
    selected_option_id: Option<&str>,
) -> Result<sage_acp_core::AdapterEgress, AdapterRuntimeError> {
    let (outcome, token) = match reply {
        PermissionReply::Deny => (
            json!({"outcome":"cancelled"}),
            sage_acp_core::EgressToken::mandatory_deny(request_id.clone(), replay),
        ),
        PermissionReply::AllowOnce | PermissionReply::AllowAlways => (
            json!({"outcome":"selected","optionId":selected_option_id.ok_or(AdapterRuntimeError::MandatoryDenyTeardown)?}),
            sage_acp_core::EgressToken::permission_allow(request_id.clone()),
        ),
        PermissionReply::AwaitUser => return Err(AdapterRuntimeError::EgressIntent),
    };
    Ok(sage_acp_core::AdapterEgress::new(
        outbound(json!({"jsonrpc":"2.0","id":wire_id,"result":{"outcome":outcome}}))?,
        token,
    ))
}
