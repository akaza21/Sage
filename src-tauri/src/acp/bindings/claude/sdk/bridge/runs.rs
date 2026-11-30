//! Claude Code also runs on its own: after a background task ends it reports
//! the task, then runs the main agent on the report, from a `system/init` to
//! a `result`. Such a run with no turn open opens one, as does an approval
//! asked with none open (a background subagent's). Before Sage's first
//! prompt Claude Code runs nothing on its own, so nothing opens a turn.

use serde_json::{Value, json};

use super::usage::context_window;
use super::{BridgeError, BridgeEvent, Inbound, Pending, SdkBridge, TurnOutcome};

impl SdkBridge {
    /// Places a main-agent frame among Claude Code's runs before it is
    /// mapped. Returns `false` for a frame of a declined run, which is dropped.
    pub(super) fn observe_run(&mut self, sdk: &Value, inbound: &mut Inbound) -> bool {
        let kind = sdk.get("type").and_then(Value::as_str);
        let starts_run = match kind {
            Some("system") => sdk.get("subtype").and_then(Value::as_str) == Some("init"),
            Some("assistant") => true,
            _ => false,
        };
        if kind == Some("system") && starts_run {
            self.requeue = sdk
                .get("capabilities")
                .and_then(Value::as_array)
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

    /// Names the turn Claude Code started on its own: its `result` answers `id`.
    pub(in crate::acp::bindings::claude::sdk) fn adopt(
        &mut self,
        id: String,
    ) -> Result<(), BridgeError> {
        if self.prompt.is_some() {
            return Err(BridgeError::Frame);
        }
        self.prompt = Some(id);
        self.interrupted = false;
        Ok(())
    }

    /// Refuses the turn Claude Code just started, before Sage shows it.
    pub(in crate::acp::bindings::claude::sdk) fn decline(
        &mut self,
    ) -> Result<Inbound, BridgeError> {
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

    /// The end of a turn opened only for approvals, once they all settled.
    pub(in crate::acp::bindings::claude::sdk) fn settled_turn_end(&mut self) -> Option<Inbound> {
        if !self.approval_turn
            || self.prompt.is_none()
            || !self.permissions.is_empty()
            || !self.answering.is_empty()
        {
            return None;
        }
        self.approval_turn = false;
        let mut inbound = Inbound::default();
        self.result(&Value::Null, &mut inbound);
        Some(inbound)
    }

    /// A turn opened only for an approval has no run an interrupt would end
    /// with a `result`, so the stop ends it here, declining what it asked.
    pub(super) fn interrupted_idle(&mut self, inbound: &mut Inbound) {
        if !self.interrupted || !self.approval_turn || self.prompt.is_none() {
            return;
        }
        self.approval_turn = false;
        self.decline_open(inbound);
        self.result(&Value::Null, inbound);
    }

    pub(super) fn finish_auth_failure(&mut self, detail: &str, inbound: &mut Inbound) {
        let Some(id) = self.prompt.take() else {
            return;
        };
        self.end_steers(inbound);
        inbound.events.extend(self.unfinished_tools());
        self.withdraw_open(inbound);
        self.end_retry(inbound);
        self.end_children(inbound);
        self.interrupted = false;
        self.auth_error = None;
        self.streamed.clear();
        inbound.events.push(BridgeEvent::TurnEnd {
            client_request_id: id,
            outcome: TurnOutcome::AuthRequired {
                detail: detail.to_owned(),
            },
        });
    }

    pub(super) fn result(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let Some(sdk) = self.turn_end(sdk) else {
            return;
        };
        let Some(id) = self.prompt.take() else {
            return;
        };
        self.end_steers(inbound);
        inbound.events.extend(self.unfinished_tools());
        self.withdraw_open(inbound);
        self.end_retry(inbound);
        self.end_children(inbound);
        self.context_size = context_window(&sdk).or(self.context_size);
        if let Some(used) = self
            .context_tokens
            .or_else(|| super::usage::result_tokens(&sdk["usage"]))
            .filter(|used| *used > 0)
        {
            self.report_context(used, inbound);
        }
        if let Some(spend) = super::usage::turn_spend(&sdk, &mut self.spend_high_water) {
            inbound.events.push(BridgeEvent::TurnSpend(spend));
        }
        let outcome = turn_outcome(&sdk, self.interrupted, self.auth_error.take());
        self.interrupted = false;
        self.streamed.clear();
        inbound.events.push(BridgeEvent::TurnEnd {
            client_request_id: id,
            outcome,
        });
    }
}

fn turn_outcome(
    sdk: &Value,
    interrupted: bool,
    auth_error: Option<super::AuthFailureKind>,
) -> TurnOutcome {
    if interrupted {
        return TurnOutcome::Cancelled;
    }
    if let Some(auth) = auth_error {
        let detail = failure_text(sdk).unwrap_or_else(|| auth.default_message().to_owned());
        return TurnOutcome::AuthRequired { detail };
    }
    let subtype = sdk.get("subtype").and_then(Value::as_str);
    let stop_reason = sdk.get("stop_reason").and_then(Value::as_str);
    let failed = sdk.get("is_error").and_then(Value::as_bool) == Some(true);
    match subtype {
        Some("error_max_turns") => TurnOutcome::MaxTurns {
            detail: failure_text(sdk).unwrap_or_else(|| max_turns_detail(sdk)),
        },
        Some("error_max_budget_usd") => TurnOutcome::Failed {
            detail: failure_text(sdk)
                .unwrap_or_else(|| "Claude reached the configured budget limit.".to_owned()),
        },
        Some("error_max_structured_output_retries") => TurnOutcome::Failed {
            detail: failure_text(sdk).unwrap_or_else(|| {
                "Claude exceeded the maximum structured output retries.".to_owned()
            }),
        },
        _ => match stop_reason {
            Some("max_tokens") => TurnOutcome::MaxTokens {
                detail: failure_text(sdk).unwrap_or_else(|| {
                    "Claude hit its maximum output limit before finishing this response.".to_owned()
                }),
            },
            Some("refusal") => TurnOutcome::Refusal {
                detail: failure_text(sdk).unwrap_or_else(|| {
                    "Claude declined to continue generating this response.".to_owned()
                }),
            },
            _ if failed => {
                let raw = failure_text(sdk).or_else(|| terminal_reason_detail(sdk));
                if let Some(text) = raw {
                    let formatted = crate::acp::runtime::error_format::format_provider_error(&text);
                    if formatted.category
                        == crate::acp::runtime::error_format::ErrorCategory::AuthRequired
                    {
                        TurnOutcome::AuthRequired {
                            detail: formatted.headline,
                        }
                    } else {
                        TurnOutcome::Failed { detail: text }
                    }
                } else {
                    TurnOutcome::Failed {
                        detail: "Claude Code stopped with an error.".to_owned(),
                    }
                }
            }
            _ => TurnOutcome::Completed,
        },
    }
}

fn max_turns_detail(sdk: &Value) -> String {
    match sdk
        .get("num_turns")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0)
    {
        Some(turns) => format!(
            "Claude reached the maximum turn limit ({turns} turns) before completing this task."
        ),
        None => "Claude reached the maximum turn limit before completing this task.".to_owned(),
    }
}

fn terminal_reason_detail(sdk: &Value) -> Option<String> {
    let reason = sdk
        .get("terminal_reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|reason| !reason.is_empty())?;
    let shown = match reason {
        "max_turns" => "Claude reached the maximum turn limit before completing this task.",
        "prompt_too_long" => "The prompt exceeded Claude's maximum context length.",
        "image_error" => "Claude could not process an attached image.",
        "model_error" => "Claude encountered a model error while generating a response.",
        "api_error" => "Claude encountered an API error while generating a response.",
        "aborted_tools" => "Claude stopped because tool execution was aborted.",
        _ => return Some(format!("Claude stopped ({reason}).")),
    };
    Some(shown.to_owned())
}

fn failure_text(sdk: &Value) -> Option<String> {
    sdk.get("result")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            let errors = sdk.get("errors")?.as_array()?;
            let joined = errors
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            (!joined.is_empty()).then_some(joined)
        })
}
