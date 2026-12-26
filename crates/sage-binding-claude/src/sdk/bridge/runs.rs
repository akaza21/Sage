use sage_acp_core::{ErrorCategory, MessageFields, format_provider_error};
use serde_json::{Value, json};

use super::usage::{context_window, result_tokens};
use super::{BridgeError, BridgeEvent, Inbound, Pending, SdkBridge, TurnOutcome};

impl SdkBridge {
    pub(super) fn observe_run(&mut self, sdk: &Value, inbound: &mut Inbound) -> bool {
        let kind = sdk.text("type");
        let starts_run = match kind {
            Some("system") => sdk.text("subtype") == Some("init"),
            Some("assistant") => true,
            _ => false,
        };
        if kind == Some("system") && starts_run {
            self.requeue = sdk
                .list("capabilities")
                .is_some_and(|all| all.iter().any(|one| one == "interrupt_requeue_taken_v1"));
        }
        if kind == Some("result") {
            self.running = false;
        } else if starts_run {
            self.running = true;
        }
        if self.declining {
            if kind == Some("result") {
                self.declining = false;
                self.streamed.clear();
                return false;
            }
            return !starts_run && !matches!(kind, Some("stream_event" | "user"));
        }
        if starts_run {
            inbound.started = self.prompted && self.prompt.is_none();
            self.run_started(inbound.started, inbound);
            self.approval_turn = false;
        }
        true
    }

    pub(in crate::sdk) fn adopt(&mut self, id: String) -> Result<(), BridgeError> {
        if self.prompt.is_some() {
            return Err(BridgeError::Frame);
        }
        self.prompt = Some(id);
        self.interrupted = false;
        Ok(())
    }

    pub(in crate::sdk) fn decline(&mut self) -> Result<Inbound, BridgeError> {
        if self.prompt.is_some() {
            return Err(BridgeError::Frame);
        }
        let mut inbound = Inbound::default();
        self.deny_open(&mut inbound);
        self.tools.clear();
        self.streamed.clear();
        if !std::mem::take(&mut self.approval_turn) {
            self.declining = true;
            let interrupt = self.control(json!({"subtype": "interrupt"}), Pending::Interrupt)?;
            inbound.replies.push(interrupt);
        }
        Ok(inbound)
    }

    pub(in crate::sdk) fn settled_turn_end(&mut self) -> Option<Inbound> {
        if !self.approval_turn
            || self.prompt.is_none()
            || !self.permissions.is_empty()
            || !self.answering.is_empty()
            || (self.answered_elsewhere.keys()).any(|tool| self.tools.contains_key(tool))
        {
            return None;
        }
        self.approval_turn = false;
        let mut inbound = Inbound::default();
        self.result(&Value::Null, &mut inbound);
        Some(inbound)
    }

    pub(super) fn interrupted_idle(&mut self, inbound: &mut Inbound) {
        if !self.interrupted || !self.approval_turn || self.prompt.is_none() {
            return;
        }
        self.approval_turn = false;
        self.decline_open(inbound);
        self.result(&Value::Null, inbound);
    }

    pub(super) fn finish_auth_failure(&mut self, detail: &str, inbound: &mut Inbound) {
        let Some(id) = self.close_turn(inbound) else {
            return;
        };
        self.auth_error = None;
        let detail = detail.to_owned();
        self.end_turn(id, TurnOutcome::AuthRequired { detail }, inbound);
    }

    pub(super) fn result(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let Some(sdk) = self.turn_end(sdk) else {
            return;
        };
        let Some(id) = self.close_turn(inbound) else {
            return;
        };
        self.context_size = context_window(&sdk).or(self.context_size);
        if let Some(used) = self
            .context_tokens
            .or_else(|| result_tokens(&sdk["usage"]))
            .filter(|used| *used > 0)
        {
            self.report_context(used, inbound);
        }
        if let Some(spend) = self.spend_high_water.turn_spend(&sdk) {
            inbound.push(BridgeEvent::TurnSpend(spend));
        }
        let outcome = turn_outcome(&sdk, self.interrupted, self.auth_error.take());
        self.end_turn(id, outcome, inbound);
    }

    fn close_turn(&mut self, inbound: &mut Inbound) -> Option<String> {
        let id = self.prompt.take()?;
        self.end_steers(inbound);
        inbound.events.extend(self.unfinished_tools());
        self.withdraw_open(inbound);
        self.end_retry(inbound);
        self.end_children(inbound);
        Some(id)
    }

    fn end_turn(&mut self, id: String, outcome: TurnOutcome, inbound: &mut Inbound) {
        self.interrupted = false;
        self.streamed.clear();
        inbound.push(BridgeEvent::TurnEnd {
            client_request_id: id,
            outcome,
        });
    }
}

fn turn_outcome(sdk: &Value, interrupted: bool, auth_error: Option<String>) -> TurnOutcome {
    if interrupted {
        return TurnOutcome::Cancelled;
    }
    let failure = failure_text(sdk);
    if let Some(auth) = auth_error {
        return TurnOutcome::AuthRequired {
            detail: failure.unwrap_or(auth),
        };
    }
    let told = |default: &str| failure.clone().unwrap_or_else(|| default.to_owned());
    match (sdk.text("subtype"), sdk.text("stop_reason")) {
        (Some("error_max_turns"), _) => TurnOutcome::MaxTurns {
            detail: told(&max_turns_detail(sdk)),
        },
        (Some("error_max_budget_usd"), _) => TurnOutcome::Failed {
            detail: told("Claude reached the configured budget limit."),
        },
        (Some("error_max_structured_output_retries"), _) => TurnOutcome::Failed {
            detail: told("Claude exceeded the maximum structured output retries."),
        },
        (_, Some("max_tokens")) => TurnOutcome::MaxTokens {
            detail: told("Claude hit its maximum output limit before finishing this response."),
        },
        (_, Some("refusal")) => TurnOutcome::Refusal {
            detail: told("Claude declined to continue generating this response."),
        },
        _ if sdk.flag("is_error") != Some(true) => TurnOutcome::Completed,
        _ => {
            let detail = failure
                .or_else(|| terminal_reason_detail(sdk))
                .unwrap_or_else(|| "Claude Code stopped with an error.".to_owned());
            let formatted = format_provider_error(&detail);
            if formatted.category == ErrorCategory::AuthRequired {
                TurnOutcome::AuthRequired {
                    detail: formatted.headline,
                }
            } else {
                TurnOutcome::Failed { detail }
            }
        }
    }
}

fn max_turns_detail(sdk: &Value) -> String {
    match sdk.number("num_turns").filter(|n| *n > 0) {
        Some(turns) => format!(
            "Claude reached the maximum turn limit ({turns} turns) before completing this task."
        ),
        None => "Claude reached the maximum turn limit before completing this task.".to_owned(),
    }
}

fn terminal_reason_detail(sdk: &Value) -> Option<String> {
    let shown = match sdk.text("terminal_reason")?.trim() {
        "" => return None,
        "max_turns" => "Claude reached the maximum turn limit before completing this task.",
        "prompt_too_long" => "The prompt exceeded Claude's maximum context length.",
        "image_error" => "Claude could not process an attached image.",
        "model_error" => "Claude encountered a model error while generating a response.",
        "api_error" => "Claude encountered an API error while generating a response.",
        "aborted_tools" => "Claude stopped because tool execution was aborted.",
        reason => return Some(format!("Claude stopped ({reason}).")),
    };
    Some(shown.to_owned())
}

fn failure_text(sdk: &Value) -> Option<String> {
    let told = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    sdk.text("result")
        .and_then(|text| told(text.trim()))
        .or_else(|| {
            let errors = sdk.list("errors")?.iter().filter_map(Value::as_str);
            let errors = errors.map(str::trim).filter(|text| !text.is_empty());
            told(&errors.collect::<Vec<_>>().join("\n"))
        })
}
