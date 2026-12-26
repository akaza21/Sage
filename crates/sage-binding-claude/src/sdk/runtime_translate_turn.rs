use sage_acp_protocol::{
    contract::SafeText,
    intent::{ExternalId, NormalizedPayload, ToolCategory},
    lifecycle::{ItemLifecycle, ToolState, TurnState},
};

use super::super::{
    bridge::{BridgeEvent, BridgeToolFinish, ToolStart, TurnOutcome},
    tools::ToolSpec,
};
use super::progress::{
    apply_display_title, apply_file_change_detail, apply_web_sources_detail, tool_output,
    turn_scoped_key,
};
use super::{SdkTranslator, TrackedTool, Turn};
use crate::SIGN_IN_REMEDIATION;
use sage_acp_core::{
    AdapterEvent, AdapterRuntimeError, MessageFields, OrAdapterError, RefusalDetail,
    ToolInsertOutcome, ToolLookup, bounded_redacted_safe_text, format_provider_error, redact_reply,
    sanitized_content_output, sanitized_read_output,
};

impl SdkTranslator {
    pub(in crate::sdk) fn translate(
        &mut self,
        event: BridgeEvent,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        match event {
            BridgeEvent::Text {
                item_id,
                text,
                complete,
            } => self.translate_text(item_id, text, complete, turn),
            BridgeEvent::Thought {
                text,
                estimated_tokens,
            } => self.translate_thought(text, estimated_tokens, turn),
            BridgeEvent::CompactionNotice => self.translate_compaction(turn),
            BridgeEvent::Plan(entries) => self.translate_plan(entries, turn),
            BridgeEvent::ToolStart(start) => self.translate_tool_start(start, turn),
            BridgeEvent::ToolRunning { id } => self.tool_running_update(&id, turn),
            BridgeEvent::ToolProgress {
                id,
                output,
                progress,
            } => self.translate_tool_progress(&id, output, progress, turn),
            BridgeEvent::ToolFinish(finish) => self.translate_tool_finish(*finish, turn),
            BridgeEvent::PermissionAsk(ask) => self.translate_permission_ask(*ask, turn),
            BridgeEvent::PermissionWithdrawn {
                wire_id,
                tool_goes_on,
            } => self.resolve_withdrawn(&wire_id, tool_goes_on, turn),
            BridgeEvent::Usage { used, size } => self.translate_usage(used, size, turn),
            BridgeEvent::TurnSpend(spend) => {
                turn.out.push(AdapterEvent::TurnSpend {
                    turn_id: turn.turn_id()?,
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
            _ => Err(AdapterRuntimeError::Frame),
        }
    }

    fn translate_tool_start(
        &mut self,
        start: ToolStart,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        let ToolStart {
            id,
            name,
            input,
            display_title,
            asked_again,
        } = start;
        self.ensure_running(turn)?;
        self.close_thought(turn)?;
        turn.replies(self.replies.held_back())?;
        let row = match self.tools.lookup(&id) {
            ToolLookup::Present(_) if !self.can_enrich_tracked_tool(&id, &input) => return Ok(()),
            ToolLookup::Present(tracked) => tracked.row.clone(),
            ToolLookup::Tombstoned => return Ok(()),
            ToolLookup::Unknown if asked_again => self.scoped(&id)?,
            ToolLookup::Unknown => turn_scoped_key(&id, None)?,
        };
        let spec = ToolSpec::from_call(&name, &input);
        let mut tracked = TrackedTool::new(row.clone(), &spec, turn.resources)?;
        tracked.output_summary = spec
            .plan_text
            .as_deref()
            .map(str::trim)
            .filter(|plan| !plan.is_empty())
            .and_then(|plan| sanitized_content_output(plan).ok())
            .and_then(|plan| SafeText::new("toolOutput", plan).ok());
        apply_display_title(&mut tracked, display_title.as_deref());
        let kept = self.tools.insert(id.clone(), tracked);
        if matches!(kept, ToolInsertOutcome::ActiveCapReached) {
            return Ok(());
        }
        let shown = turn.out.len();
        let opened = self.diffs.open_tool_diffs(&id, &row, &spec.diffs, turn)?;
        if let (Some(summary), Some(tracked)) = (opened, self.tools.get_mut(&id)) {
            apply_file_change_detail(tracked, summary, false);
        }
        self.push_tool_event(&id, ItemLifecycle::Streaming, turn)?;
        turn.out[shown..].rotate_right(1);
        Ok(())
    }

    fn translate_tool_finish(
        &mut self,
        finish: BridgeToolFinish,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        let BridgeToolFinish {
            id,
            failed,
            is_create,
            text,
            exit_code,
            original_file,
            images,
            web_sources,
        } = finish;
        self.ensure_running(turn)?;
        let Some(tool) = self
            .tools
            .get_mut(&id)
            .filter(|tool| !tool.state.is_terminal())
        else {
            return Ok(());
        };
        let shown = turn.out.len();
        let original = original_file.as_deref();
        let changed = self
            .diffs
            .settle_tool_diffs(&id, !failed, is_create, original, turn)?;
        tool.state = if failed {
            ToolState::Failed
        } else {
            ToolState::Completed
        };
        tool.execution.exit_code = exit_code.or(tool.execution.exit_code);
        if let Some(summary) = changed {
            apply_file_change_detail(tool, summary, is_create);
        } else if is_create && tool.category == ToolCategory::Edit {
            tool.category = ToolCategory::Create;
        }
        apply_web_sources_detail(tool, web_sources);
        if let Some(raw) = text {
            let formatted = if tool.category == ToolCategory::Read {
                sanitized_read_output(&raw).ok()
            } else {
                tool_output(tool.category, &raw)
            };
            tool.output_summary = formatted
                .and_then(|text| bounded_redacted_safe_text("toolOutput", &text).ok())
                .or(tool.output_summary.take());
        } else if !failed && self.diffs.has_for_tool(&id) {
            tool.output_summary = None;
        }
        self.tools.mark_terminal(&id);
        self.tools.set_pinned(&id, false);
        self.push_tool_event(&id, ItemLifecycle::Completed, turn)?;
        turn.out[shown..].rotate_right(1);
        for (index, payload) in images.into_iter().enumerate() {
            let key = self.scoped(&format!("{id}:img:{index}"))?;
            turn.item(&key, ItemLifecycle::Completed, None, payload)?;
        }
        Ok(())
    }

    fn translate_usage(
        &mut self,
        used: u64,
        size: Option<u64>,
        turn: &mut Turn<'_>,
    ) -> Result<(), AdapterRuntimeError> {
        self.context_window = size.or(self.context_window);
        if !turn.is_open() || used == 0 {
            return Ok(());
        }
        self.ensure_running(turn)?;
        turn.out.push(AdapterEvent::Usage {
            turn_id: turn.turn_id()?,
            payload: NormalizedPayload::Usage {
                input_tokens: used,
                output_tokens: 0,
                context_window: self.context_window.and_then(|size| size.try_into().ok()),
            },
        });
        Ok(())
    }

    pub(in crate::sdk) fn translate_turn_end(
        &mut self,
        outcome: TurnOutcome,
        turn: &mut Turn<'_>,
    ) -> Result<Option<RefusalDetail>, AdapterRuntimeError> {
        if let TurnOutcome::AuthRequired { detail } = outcome {
            self.start_over(None);
            return Ok(auth_refusal_detail(&detail));
        }
        self.ensure_running(turn)?;
        let succeeded = outcome == TurnOutcome::Completed;
        turn.replies(self.replies.close_all(succeeded))?;
        self.diffs.settle_open(succeeded, turn)?;
        let state = match outcome {
            TurnOutcome::Completed => TurnState::Completed,
            TurnOutcome::Cancelled => TurnState::Cancelled,
            TurnOutcome::MaxTokens { detail } => {
                let advice = "Output reached the model's token limit. Ask the agent to continue.";
                self.turn_failed(&detail, Some(advice), turn)?
            }
            TurnOutcome::MaxTurns { detail } => {
                let advice =
                    "Reached turn limit before finishing. Send another message to continue.";
                self.turn_failed(&detail, Some(advice), turn)?
            }
            TurnOutcome::Refusal { detail } => {
                let advice =
                    "The model declined this request. Rephrase your prompt or switch models.";
                self.turn_failed(&detail, Some(advice), turn)?
            }
            TurnOutcome::Failed { detail } | TurnOutcome::AuthRequired { detail } => {
                self.turn_failed(&detail, None, turn)?
            }
        };
        turn.out.push(AdapterEvent::Turn {
            id: turn.turn_id()?,
            state,
        });
        self.start_over(None);
        Ok(None)
    }

    fn turn_failed(
        &self,
        detail: &str,
        advice: Option<&'static str>,
        turn: &mut Turn<'_>,
    ) -> Result<TurnState, AdapterRuntimeError> {
        let formatted = format_provider_error(detail);
        let message = clean_terminal_message(&formatted.headline);
        if let (Some(text), None) = (&message, advice) {
            let scope = self.turn_scope.as_deref().unwrap_or("turn");
            let key = ExternalId::new("externalItemId", format!("error:{scope}")).or_frame()?;
            let error = NormalizedPayload::Error {
                kind: None,
                code: SafeText::new("errorCode", "claude_error").or_frame()?,
                message: SafeText::new("errorMessage", text.as_str()).or_frame()?,
                retryable: false,
                reason: None,
            };
            turn.item(&key, ItemLifecycle::Failed, None, error)?;
        }
        turn.out.push(AdapterEvent::TerminalReason {
            id: turn.turn_id()?,
            reason: formatted.reason,
            message,
            remediation: formatted.remediation.or(advice),
            resets_at_ms: None,
        });
        Ok(TurnState::Failed)
    }
}

pub(in crate::sdk) fn conversation_missing(sdk: &serde_json::Value) -> bool {
    let mut errors = sdk.list("errors").into_iter().flatten();
    sdk["type"] == "result"
        && errors.any(|error| {
            let error = error.as_str().unwrap_or_default();
            error.starts_with("No conversation found with session ID")
        })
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
