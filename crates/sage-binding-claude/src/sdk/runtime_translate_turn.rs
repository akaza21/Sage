use sage_acp_protocol::{
    contract::SafeText,
    intent::{ExternalId, NormalizedPayload, ToolCategory},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

use super::super::{
    bridge::{BridgeToolFinish, TurnOutcome},
    tools::ToolSpec,
    tools_result::{spec_execution, spec_input_summary},
};
use super::progress::{
    apply_display_title, apply_file_change_detail, apply_web_sources_detail, map_locations,
    turn_scoped_key,
};
use super::{SdkTranslator, TrackedTool, TurnIds};
use crate::SIGN_IN_REMEDIATION;
use sage_acp_core::redact_reply;
use sage_acp_core::{AdapterEvent, AdapterRuntimeError, RefusalDetail, ResourceMapper};
use sage_acp_core::{
    normalized_label_text, sanitized_command_output, sanitized_content_output,
    sanitized_read_output,
};

pub(in crate::sdk) struct ToolStartInput {
    pub(in crate::sdk) id: String,
    pub(in crate::sdk) name: String,
    pub(in crate::sdk) input: serde_json::Value,
    pub(in crate::sdk) display_title: Option<String>,
    pub(in crate::sdk) asked_again: bool,
}

impl SdkTranslator {
    pub(in crate::sdk) fn translate_tool_start(
        &mut self,
        start: ToolStartInput,
        identity: &TurnIds<'_>,
        resources: &dyn ResourceMapper,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let ToolStartInput {
            id,
            name,
            input,
            display_title,
            asked_again,
        } = start;
        self.ensure_running(identity, out)?;
        self.close_thought(identity, out)?;
        self.flush_open_streams_before_tool(identity, out)?;
        match self.tools.lookup(&id) {
            sage_acp_core::ToolLookup::Present(_) => {
                if !self.can_enrich_tracked_tool(&id, &input) {
                    return Ok(());
                }
            }
            sage_acp_core::ToolLookup::Tombstoned => return Ok(()),
            sage_acp_core::ToolLookup::Unknown => {}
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
        let roots = resources.lexical_roots();
        let input_summary = spec_input_summary(&spec, &roots);
        let execution = spec_execution(&spec);
        let output_summary = spec
            .plan_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|s| sanitized_content_output(s).ok())
            .and_then(|s| SafeText::new("toolOutput", s).ok());
        let row = match self.tools.get(&id) {
            Some(tracked) => tracked.row.clone(),
            None => turn_scoped_key(&id, self.turn_scope.as_deref().filter(|_| asked_again))?,
        };
        let mut tracked = TrackedTool {
            row: row.clone(),
            state: ToolState::InProgress,
            category: spec.category,
            label,
            generic_label,
            input_summary,
            output_summary,
            locations,
            execution,
        };
        apply_display_title(&mut tracked, display_title.as_deref());
        if matches!(
            self.tools.insert(id.clone(), tracked),
            sage_acp_core::ToolInsertOutcome::ActiveCapReached
        ) {
            return Ok(());
        }
        let mut diff_events = Vec::new();
        if !spec.diffs.is_empty()
            && let Some(summary) = self.diffs.open_tool_diffs(
                &id,
                &row,
                &spec.diffs,
                resources,
                &|k| identity.item_id(k),
                &mut diff_events,
            )?
            && let Some(tracked) = self.tools.get_mut(&id)
        {
            apply_file_change_detail(tracked, summary, false);
        }
        self.push_tool_event(&id, ItemLifecycle::Streaming, identity, out)?;
        out.extend(diff_events);
        Ok(())
    }

    pub(in crate::sdk) fn translate_tool_finish(
        &mut self,
        finish: BridgeToolFinish,
        identity: &TurnIds<'_>,
        resources: &dyn ResourceMapper,
        out: &mut Vec<AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        let BridgeToolFinish {
            id,
            name: _,
            failed,
            is_create,
            text,
            exit_code,
            original_file,
            images,
            web_sources,
        } = finish;
        self.ensure_running(identity, out)?;
        if self.tools.get(&id).is_none_or(|t| t.state.is_terminal()) {
            return Ok(());
        }
        let mut diff_events = Vec::new();
        let diff_summary = self.diffs.settle_tool_diffs(
            super::diffs::SettleDiffParams {
                tool_id: &id,
                succeeded: !failed,
                is_create,
                original_file: original_file.as_deref(),
            },
            resources,
            &|k| identity.item_id(k),
            &mut diff_events,
        )?;
        let Some(tool) = self.tools.get_mut(&id) else {
            return Ok(());
        };
        tool.state = if failed {
            ToolState::Failed
        } else {
            ToolState::Completed
        };
        if let Some(code) = exit_code {
            tool.execution.exit_code = Some(code);
        }
        if let Some(summary) = diff_summary {
            apply_file_change_detail(tool, summary, is_create);
        } else if is_create && tool.category == ToolCategory::Edit {
            tool.category = ToolCategory::Create;
        }
        apply_web_sources_detail(tool, web_sources);
        if let Some(raw) = text {
            let formatted = match tool.category {
                ToolCategory::Execute => sanitized_command_output(&raw).ok(),
                ToolCategory::Read => sanitized_read_output(&raw).ok(),
                _ => sanitized_content_output(&raw).ok(),
            };
            if let Some(safe) = formatted.and_then(|s| {
                sage_acp_core::bounded_redacted_safe_text::<65_536>("toolOutput", &s).ok()
            }) {
                tool.output_summary = Some(safe);
            }
        } else if !failed && self.diffs.has_for_tool(&id) {
            tool.output_summary = None;
        }
        self.tools.mark_terminal(&id);
        self.tools.set_pinned(&id, false);
        self.push_tool_event(&id, ItemLifecycle::Completed, identity, out)?;
        out.extend(diff_events);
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

    pub(in crate::sdk) fn translate_usage(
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

    pub(in crate::sdk) fn translate_turn_end(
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
                let formatted = sage_acp_core::format_provider_error(&detail);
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
                let formatted = sage_acp_core::format_provider_error(&detail);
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
                let formatted = sage_acp_core::format_provider_error(&detail);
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
                let formatted = sage_acp_core::format_provider_error(&detail);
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
                            reason: None,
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

    pub(in crate::sdk) fn translate_turn_spend(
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

pub(in crate::sdk) fn auth_refusal_detail(message: &str) -> Option<RefusalDetail> {
    let trimmed = message.trim();
    let msg = (!trimmed.is_empty()).then(|| super::super::bridge::notices_clip(trimmed, 512));
    RefusalDetail::new(msg.as_deref(), Some(SIGN_IN_REMEDIATION))
}

fn clean_terminal_message(detail: &str) -> Option<SafeText<8192>> {
    let redacted = redact_reply("turnTerminalReasonMessage", detail.trim(), 8192).ok()?;
    let trimmed = redacted.trim();
    (!trimmed.is_empty())
        .then(|| SafeText::new("turnTerminalReasonMessage", trimmed).ok())
        .flatten()
}

pub(in crate::sdk) fn conversation_missing(sdk: &serde_json::Value) -> bool {
    sdk["type"] == "result"
        && sdk["errors"].as_array().is_some_and(|errors| {
            errors
                .iter()
                .filter_map(serde_json::Value::as_str)
                .any(|error| error.starts_with("No conversation found with session ID"))
        })
}
