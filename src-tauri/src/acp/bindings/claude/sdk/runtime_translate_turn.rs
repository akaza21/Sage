//! Direct translation for Claude Code turn lifecycle events (`ToolStart`,
//! `ToolFinish`, `Usage`, `TurnEnd`, and auth refusals) into `AdapterEvent`.

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{
        ExternalId, NormalizedPayload, SafeResourceLocation, ToolCategory, ToolExecution,
        UnavailableResourceReason,
    },
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};
use sage_core::limits::{COMMAND_RESOURCE_LIMIT, LIMITS};
use sha2::{Digest, Sha256};

use super::super::{bridge::TurnOutcome, tools::ToolSpec};
use super::{MAX_TRACKED_TOOLS, SdkTranslator, TrackedTool, TurnIds};
use crate::acp::bindings::{
    adapter::{AdapterEvent, AdapterRuntimeError, RefusalDetail, ResourceMapper},
    claude::{CLAUDE_PROFILE_ID, profile_for},
    command_summary::sanitize_command_summary,
    standard_acp::sanitize::{
        normalized_label_text, sanitized_command_output, sanitized_content_output,
        sanitized_read_output,
    },
};
use crate::acp::redaction::text::redact_reply;

pub(in crate::acp::bindings::claude::sdk) struct ToolFinishData {
    pub(in crate::acp::bindings::claude::sdk) id: String,
    pub(in crate::acp::bindings::claude::sdk) failed: bool,
    pub(in crate::acp::bindings::claude::sdk) text: Option<String>,
    pub(in crate::acp::bindings::claude::sdk) exit_code: Option<i32>,
    pub(in crate::acp::bindings::claude::sdk) original_file: Option<String>,
    pub(in crate::acp::bindings::claude::sdk) images: Vec<NormalizedPayload>,
}

impl SdkTranslator {
    pub(in crate::acp::bindings::claude::sdk) fn translate_tool_start(
        &mut self,
        id: String,
        name: String,
        input: serde_json::Value,
        identity: &TurnIds<'_>,
        resources: &dyn ResourceMapper,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        self.ensure_running(identity, out)?;
        self.close_thought(identity, out)?;
        self.flush_open_streams_before_tool(identity, out)?;
        if self.tools.contains_key(&id) {
            if !self.can_enrich_tracked_tool(&id, &input) {
                return Ok(());
            }
        } else {
            if self.tools.len() >= MAX_TRACKED_TOOLS {
                self.tools.retain(|_, tool| !tool.state.is_terminal());
            }
            if self.tools.len() >= MAX_TRACKED_TOOLS
                || self.tracked_item_count() >= LIMITS.wire.items_per_turn as usize
            {
                return Err(AdapterRuntimeError::BatchCount);
            }
        }
        let spec = ToolSpec::from_call(&name, &input);
        let locations = map_locations(&spec.paths, resources)?;
        let diff_label = (!spec.diffs.is_empty())
            .then(|| super::diffs::DiffStore::tool_label(&spec.diffs, resources))
            .flatten();
        let (label, generic_label) = match diff_label {
            Some(l) => (l, false),
            None => (
                normalized_label_text::<512>("toolLabel", &spec.label)
                    .map_err(|_| AdapterRuntimeError::Frame)?,
                spec.generic_label,
            ),
        };
        let input_summary = spec
            .command
            .as_deref()
            .and_then(|c| sanitize_command_summary(c).ok())
            .and_then(|s| SafeText::new("toolInput", s.as_str().trim()).ok())
            .filter(|s| !s.as_str().is_empty())
            .or_else(|| {
                spec.web_search_query
                    .as_deref()
                    .and_then(|q| sanitize_command_summary(q).ok())
                    .and_then(|s| SafeText::new("toolInput", s.as_str().trim()).ok())
            });
        let output_summary = spec
            .plan_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| sanitized_content_output(s).ok())
            .and_then(|s| SafeText::new("toolOutput", s).ok());
        self.tools.insert(
            id.clone(),
            TrackedTool {
                state: ToolState::InProgress,
                category: spec.category,
                label,
                generic_label,
                input_summary,
                output_summary,
                locations,
                execution: ToolExecution::default(),
            },
        );
        self.push_tool_event(&id, ItemLifecycle::Streaming, identity, out)?;
        if !spec.diffs.is_empty() {
            self.diffs.open_tool_diffs(
                &id,
                &spec.diffs,
                resources,
                &|k| identity.item_id(k),
                out,
            )?;
        }
        Ok(())
    }

    pub(in crate::acp::bindings::claude::sdk) fn translate_tool_finish(
        &mut self,
        finish: ToolFinishData,
        identity: &TurnIds<'_>,
        resources: &dyn ResourceMapper,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let ToolFinishData {
            id,
            failed,
            text,
            exit_code,
            original_file,
            images,
        } = finish;
        self.ensure_running(identity, out)?;
        let Some(tool) = self.tools.get_mut(&id) else {
            return Ok(());
        };
        if tool.state.is_terminal() {
            return Ok(());
        }
        tool.state = if failed {
            ToolState::Failed
        } else {
            ToolState::Completed
        };
        if let Some(code) = exit_code {
            tool.execution.exit_code = Some(code);
        }
        if let Some(raw) = text {
            let formatted = match tool.category {
                ToolCategory::Execute => sanitized_command_output(&raw).ok(),
                ToolCategory::Read => sanitized_read_output(&raw).ok(),
                _ => sanitized_content_output(&raw).ok(),
            };
            if let Some(safe) = formatted.and_then(|s| SafeText::new("toolOutput", s).ok()) {
                tool.output_summary = Some(safe);
            }
        } else if !failed && self.diffs.has_for_tool(&id) {
            tool.output_summary = None;
        }
        self.push_tool_event(&id, ItemLifecycle::Completed, identity, out)?;
        self.diffs.settle_tool_diffs(
            &id,
            !failed,
            original_file.as_deref(),
            resources,
            &|k| identity.item_id(k),
            out,
        )?;
        for (index, payload) in images.into_iter().enumerate() {
            let key = turn_scoped_key(&format!("{id}:img:{index}"), self.turn_scope.as_deref())?;
            out.push(AdapterEvent::Item {
                id: identity.item_id(&key)?,
                lifecycle: ItemLifecycle::Completed,
                tool_state: None,
                payload,
            });
        }
        Ok(())
    }

    pub(in crate::acp::bindings::claude::sdk) fn translate_usage(
        &mut self,
        used: u64,
        size: Option<u64>,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        if let Some(w) = size {
            self.context_window = Some(w);
        }
        if identity.turn.is_none() || used == 0 {
            return Ok(());
        }
        self.ensure_running(identity, out)?;
        out.push(AdapterEvent::Usage {
            turn_id: identity.turn_id()?,
            payload: NormalizedPayload::Usage {
                input_tokens: used,
                output_tokens: 0,
                context_window: size
                    .or(self.context_window)
                    .and_then(|w| u32::try_from(w).ok()),
            },
        });
        Ok(())
    }

    pub(in crate::acp::bindings::claude::sdk) fn translate_turn_end(
        &mut self,
        outcome: TurnOutcome,
        identity: &TurnIds<'_>,
        resources: &dyn ResourceMapper,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<Option<RefusalDetail>, AdapterRuntimeError> {
        if let TurnOutcome::AuthRequired { detail } = outcome {
            self.turn_scope = None;
            self.turn_running_emitted = false;
            self.clear_turn_items();
            return Ok(auth_refusal_detail(&detail));
        }
        self.ensure_running(identity, out)?;
        let succeeded = matches!(outcome, TurnOutcome::Completed);
        self.close_open_items(succeeded, identity, out)?;
        self.diffs
            .drain_remaining(succeeded, resources, &|k| identity.item_id(k), out)?;
        match outcome {
            TurnOutcome::Completed => {
                out.push(AdapterEvent::Turn {
                    id: identity.turn_id()?,
                    state: TurnState::Completed,
                });
            }
            TurnOutcome::Cancelled => {
                out.push(AdapterEvent::Turn {
                    id: identity.turn_id()?,
                    state: TurnState::Cancelled,
                });
            }
            TurnOutcome::MaxTokens { detail } => {
                let formatted = crate::acp::runtime::error_format::format_provider_error(&detail);
                let msg = clean_terminal_message(&formatted.headline);
                out.push(AdapterEvent::TerminalReason {
                    id: identity.turn_id()?,
                    reason: formatted.reason,
                    message: msg,
                    remediation: formatted.remediation.or(Some(
                        "Output reached the model's token limit. Ask the agent to continue.",
                    )),
                    resets_at_ms: None,
                });
                out.push(AdapterEvent::Turn {
                    id: identity.turn_id()?,
                    state: TurnState::Failed,
                });
            }
            TurnOutcome::MaxTurns { detail } => {
                let formatted = crate::acp::runtime::error_format::format_provider_error(&detail);
                let msg = clean_terminal_message(&formatted.headline);
                out.push(AdapterEvent::TerminalReason {
                    id: identity.turn_id()?,
                    reason: formatted.reason,
                    message: msg,
                    remediation: formatted.remediation.or(Some(
                        "Reached turn limit before finishing. Send another message to continue.",
                    )),
                    resets_at_ms: None,
                });
                out.push(AdapterEvent::Turn {
                    id: identity.turn_id()?,
                    state: TurnState::Failed,
                });
            }
            TurnOutcome::Refusal { detail } => {
                let formatted = crate::acp::runtime::error_format::format_provider_error(&detail);
                let msg = clean_terminal_message(&formatted.headline);
                out.push(AdapterEvent::TerminalReason {
                    id: identity.turn_id()?,
                    reason: formatted.reason,
                    message: msg,
                    remediation: formatted.remediation.or(Some(
                        "The model declined this request. Rephrase your prompt or switch models.",
                    )),
                    resets_at_ms: None,
                });
                out.push(AdapterEvent::Turn {
                    id: identity.turn_id()?,
                    state: TurnState::Failed,
                });
            }
            TurnOutcome::Failed { detail } => {
                let formatted = crate::acp::runtime::error_format::format_provider_error(&detail);
                let msg = clean_terminal_message(&formatted.headline);
                if let Some(ref text) = msg {
                    let err_key = ExternalId::new(
                        "externalItemId",
                        format!("error:{}", self.turn_scope.as_deref().unwrap_or("turn")),
                    )
                    .map_err(|_| AdapterRuntimeError::Frame)?;
                    out.push(AdapterEvent::Item {
                        id: identity.item_id(&err_key)?,
                        lifecycle: ItemLifecycle::Failed,
                        tool_state: None,
                        payload: NormalizedPayload::Error {
                            kind: None,
                            code: SafeText::new("errorCode", "claude_error")
                                .map_err(|_| AdapterRuntimeError::Frame)?,
                            message: SafeText::new("errorMessage", text.as_str())
                                .map_err(|_| AdapterRuntimeError::Frame)?,
                            retryable: false,
                        },
                    });
                }
                out.push(AdapterEvent::TerminalReason {
                    id: identity.turn_id()?,
                    reason: formatted.reason,
                    message: msg,
                    remediation: formatted.remediation,
                    resets_at_ms: None,
                });
                out.push(AdapterEvent::Turn {
                    id: identity.turn_id()?,
                    state: TurnState::Failed,
                });
            }
            TurnOutcome::AuthRequired { .. } => unreachable!("handled above"),
        }
        self.turn_scope = None;
        self.turn_running_emitted = false;
        self.clear_turn_items();
        Ok(None)
    }

    pub(in crate::acp::bindings::claude::sdk) fn translate_turn_spend(
        &self,
        spend: sage_acp_protocol::usage::TurnSpendReport,
        identity: &TurnIds<'_>,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let turn_id = identity.turn_id()?;
        out.push(AdapterEvent::TurnSpend {
            turn_id,
            input_tokens: spend.input_tokens,
            output_tokens: spend.output_tokens,
            cache_read_tokens: spend.cache_read_tokens,
            cache_write_tokens: spend.cache_write_tokens,
            cost_micros: spend.cost_micros,
            model_id: spend.model_id,
            provider_id: spend.provider_id,
        });
        Ok(())
    }
}

pub(in crate::acp::bindings::claude::sdk) fn auth_refusal_detail(
    message: &str,
) -> Option<RefusalDetail> {
    let trimmed = message.trim();
    let msg = (!trimmed.is_empty()).then(|| super::super::bridge::notices_clip(trimmed, 512));
    let remediation = profile_for(CLAUDE_PROFILE_ID).map(|profile| profile.remediation);
    RefusalDetail::new(msg.as_deref(), remediation)
}

fn clean_terminal_message(detail: &str) -> Option<SafeText<8192>> {
    let redacted = redact_reply("turnTerminalReasonMessage", detail.trim(), 8192).ok()?;
    let trimmed = redacted.trim();
    if trimmed.is_empty() {
        return None;
    }
    SafeText::new("turnTerminalReasonMessage", trimmed).ok()
}

pub(super) fn turn_scoped_key(
    key: &str,
    scope: Option<&str>,
) -> Result<ExternalId, AdapterRuntimeError> {
    let scoped = match scope {
        Some(scope) => format!("{key}:{scope}"),
        None => key.to_owned(),
    };
    let final_key = if scoped.len() <= 512 {
        scoped
    } else {
        format!("item:{:x}", Sha256::digest(scoped.as_bytes()))
    };
    ExternalId::new("externalItemId", final_key).map_err(|_| AdapterRuntimeError::Frame)
}

pub(super) fn map_locations(
    paths: &[String],
    resources: &dyn ResourceMapper,
) -> Result<BoundedVec<SafeResourceLocation, COMMAND_RESOURCE_LIMIT>, AdapterRuntimeError> {
    let mut locs = Vec::new();
    for path in paths.iter().take(COMMAND_RESOURCE_LIMIT) {
        let loc = match resources.map_existing(path) {
            Ok(resource) => SafeResourceLocation::Resource { resource },
            Err(UnavailableResourceReason::Missing) => match resources.map_missing_display(path) {
                Some(resource) => SafeResourceLocation::Resource { resource },
                None => SafeResourceLocation::unavailable(UnavailableResourceReason::Missing),
            },
            Err(reason) => SafeResourceLocation::unavailable(reason),
        };
        if !locs.contains(&loc) {
            locs.push(loc);
        }
    }
    BoundedVec::new("toolLocations", locs).map_err(|_| AdapterRuntimeError::Frame)
}
