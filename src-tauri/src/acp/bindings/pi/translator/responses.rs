use super::*;

impl PiTranslator {
    /// A configuration read or change is in flight; a refresh waits for it.
    pub(in crate::acp::bindings::pi) fn configuration_refresh_pending(&self) -> bool {
        self.pending.values().any(|request| {
            matches!(
                request.kind,
                PendingKind::Configuration
                    | PendingKind::ConfigurationModels
                    | PendingKind::Models
                    | PendingKind::ThinkingLevels
                    | PendingKind::State
                    | PendingKind::SetModel
                    | PendingKind::SetThinkingLevel
            )
        })
    }

    /// Sage's own model change is in flight.
    pub(in crate::acp::bindings::pi) fn set_model_pending(&self) -> bool {
        self.pending
            .values()
            .any(|request| request.kind == PendingKind::SetModel)
    }

    pub(super) fn ingest_response(
        &mut self,
        response: Response,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        let fingerprint = response_fingerprint(&response);
        let Some(request) = self.pending.remove(&response.id) else {
            return self.classify_repeated_response(&response, fingerprint);
        };
        let kind = request.kind;
        let closed = self.closed_config_requests.remove(&response.id)
            || (kind.is_config()
                && self
                    .active
                    .as_ref()
                    .is_some_and(|turn| turn.authority_denied));
        if response.command != kind.command() {
            self.clear_pending_setting(kind);
            if matches!(kind, PendingKind::State | PendingKind::Models) {
                self.reset_initialization();
            }
            return Err(AdapterError::Correlation);
        }
        self.remember_response(&response, fingerprint);
        if request.owner.is_some()
            && self.active.as_ref().is_none_or(|turn| {
                request.owner != Some(turn.lifecycle.owner) || turn.lifecycle.terminal().is_some()
            })
        {
            return Ok(vec![AdapterOutput::LateIgnored]);
        }
        if closed {
            self.clear_pending_setting(kind);
            return Ok(vec![AdapterOutput::LateIgnored]);
        }
        // A native reply goes back to the caller that asked for it; Pi's
        // refusal is that caller's to report, not a transcript error.
        if let (PendingKind::Native(command), false) = (kind, response.success) {
            return Ok(vec![AdapterOutput::NativeReply {
                command_id: response.id,
                command,
                data: None,
            }]);
        }
        // A read Sage made on its own is retried with the next prompt, quietly.
        if !response.success
            && matches!(
                kind,
                PendingKind::Configuration | PendingKind::ConfigurationModels
            )
        {
            return Ok(vec![AdapterOutput::ConfigurationChanged]);
        }
        if !response.success && kind == PendingKind::Commands {
            return Ok(vec![AdapterOutput::Commands(serde_json::json!([]))]);
        }
        if !response.success && !matches!(kind, PendingKind::Steer | PendingKind::ClearQueue) {
            if kind == PendingKind::Resume {
                self.resuming = None;
            }
            self.clear_pending_setting(kind);
            if matches!(
                kind,
                PendingKind::SetModel
                    | PendingKind::SetThinkingLevel
                    | PendingKind::SetAutoCompaction
            ) {
                return Err(AdapterError::ConfigMutationRejected);
            }
            // A compaction whose `compaction_end` gave Pi's reason needs no
            // second, generic failure.
            let explained = kind == PendingKind::Compact
                && self
                    .active
                    .as_ref()
                    .is_some_and(|turn| turn.compaction_failure_shown);
            let message = response
                .error
                .as_deref()
                .and_then(super::events::failure_text);
            let mut output = Vec::new();
            if !explained {
                output.push(AdapterOutput::Error {
                    code: "command_failed",
                    message: message.clone(),
                });
            }
            if kind.starts_turn() {
                let active = self.active.as_mut().ok_or(AdapterError::StaleIntent)?;
                if active.lifecycle.acknowledged(false, false)? {
                    // Pi's reason, such as a missing sign-in, is the turn's.
                    for settled in self.finish_turn(TerminalOutcome::Failed)? {
                        if matches!(
                            settled,
                            AdapterOutput::TurnTerminal {
                                outcome: TerminalOutcome::Failed,
                                ..
                            }
                        ) && message.is_some()
                        {
                            output.push(AdapterOutput::FailureDetail {
                                message: message.clone(),
                            });
                        }
                        output.push(settled);
                    }
                }
            } else if kind == PendingKind::Abort {
                let active = self.active.as_mut().ok_or(AdapterError::StaleIntent)?;
                active.lifecycle.resolve_abort(false);
            } else if matches!(kind, PendingKind::State | PendingKind::Models) {
                self.reset_initialization();
            }
            return Ok(output);
        }
        match kind {
            PendingKind::Configuration => Ok(vec![parse_state(&response.data).map_or(
                AdapterOutput::ConfigurationChanged,
                AdapterOutput::Configuration,
            )]),
            PendingKind::ConfigurationModels => {
                Ok(vec![parse_models(&response.data).map_or(
                    AdapterOutput::ConfigurationChanged,
                    AdapterOutput::Models,
                )])
            }
            PendingKind::State => {
                let state = match parse_state(&response.data) {
                    Ok(state) => state,
                    Err(error) => {
                        self.reset_initialization();
                        return Err(error);
                    }
                };
                let mut output = vec![AdapterOutput::State(state)];
                self.note_initialization(&response.id, PendingKind::State, &mut output);
                Ok(output)
            }
            PendingKind::Models => {
                let models = match parse_models(&response.data) {
                    Ok(models) => models,
                    Err(error) => {
                        self.reset_initialization();
                        return Err(error);
                    }
                };
                let mut output = vec![AdapterOutput::Models(models)];
                self.note_initialization(&response.id, PendingKind::Models, &mut output);
                Ok(output)
            }
            PendingKind::SetModel => Ok(vec![AdapterOutput::ModelSelected(
                self::payload::parse_model(&response.data)?,
            )]),
            PendingKind::Commands => Ok(vec![AdapterOutput::Commands(
                response.data["commands"].clone(),
            )]),
            PendingKind::ThinkingLevels => Ok(vec![AdapterOutput::ThinkingLevels(
                self::payload::parse_thinking_levels(&response.data)?,
            )]),
            PendingKind::SetThinkingLevel => {
                let (id, level) = self
                    .pending_thinking
                    .take()
                    .ok_or(AdapterError::Correlation)?;
                if id != response.id {
                    return Err(AdapterError::Correlation);
                }
                Ok(vec![AdapterOutput::ThinkingSelected(level)])
            }
            PendingKind::SetAutoCompaction => {
                let (id, enabled) = self
                    .pending_auto_compaction
                    .take()
                    .ok_or(AdapterError::Correlation)?;
                if id != response.id {
                    return Err(AdapterError::Correlation);
                }
                Ok(vec![AdapterOutput::AutoCompactionSelected(enabled)])
            }
            PendingKind::NewSession => {
                let id = parse_state(&response.data)?
                    .session_key()
                    .ok_or(AdapterError::Malformed)?;
                validate_id("session ID", &id)?;
                self.active = None;
                Ok(vec![AdapterOutput::SessionOpened(id)])
            }
            PendingKind::Resume => {
                let id = self.resuming.take().ok_or(AdapterError::Correlation)?;
                if response.data.get("cancelled").and_then(Value::as_bool) == Some(true) {
                    return Ok(vec![AdapterOutput::Error {
                        code: "session_switch_cancelled",
                        message: None,
                    }]);
                }
                self.active = None;
                Ok(vec![AdapterOutput::SessionOpened(id)])
            }
            PendingKind::Prompt | PendingKind::Compact => {
                let active = self.active.as_mut().ok_or(AdapterError::StaleIntent)?;
                let handled = kind == PendingKind::Compact
                    || response.data.get("disposition").and_then(Value::as_str) == Some("handled");
                if active.lifecycle.acknowledged(true, handled)? {
                    return self.finish_turn(TerminalOutcome::Completed);
                }
                Ok(vec![AdapterOutput::CommandAccepted { command: "prompt" }])
            }
            // A steer Pi answered keeps the extension-message marker it took,
            // even when `accepted` is false: Pi may already have queued and
            // echoed the text, so giving the marker back could show that echo
            // twice. Only a steer that never reached Pi gives it back.
            PendingKind::Steer => Ok(vec![AdapterOutput::SteerResolved {
                accepted: response.success
                    && self
                        .active
                        .as_ref()
                        .is_some_and(|turn| !turn.authority_denied),
                command_id: response.id,
            }]),
            // Clearing only guards the next prompt; there is nothing to show.
            PendingKind::ClearQueue => Ok(vec![AdapterOutput::Absorbed]),
            PendingKind::Abort => {
                self.active
                    .as_mut()
                    .ok_or(AdapterError::StaleIntent)?
                    .lifecycle
                    .resolve_abort(true);
                Ok(vec![AdapterOutput::CommandAccepted { command: "abort" }])
            }
            PendingKind::Messages => Ok(vec![AdapterOutput::Messages(parse_messages(
                &response.data,
            )?)]),
            PendingKind::Entries => {
                Ok(vec![AdapterOutput::Entries(parse_entries(&response.data)?)])
            }
            PendingKind::Native(command) => Ok(vec![AdapterOutput::NativeReply {
                command_id: response.id,
                command,
                data: Some(response.data),
            }]),
        }
    }

    fn classify_repeated_response(
        &self,
        response: &Response,
        fingerprint: u64,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        match self.completed.get(&response.id) {
            Some(completed)
                if completed.command == response.command
                    && completed.success == response.success
                    && completed.payload_fingerprint == fingerprint =>
            {
                let closed = self.active.as_ref().is_some_and(|turn| {
                    turn.lifecycle.terminal().is_some() || turn.authority_denied
                }) && matches!(
                    response.command.as_str(),
                    "set_model"
                        | "set_thinking_level"
                        | "set_auto_compaction"
                        | "get_available_thinking_levels"
                        | "get_state"
                );
                Ok(vec![if closed {
                    AdapterOutput::LateIgnored
                } else {
                    AdapterOutput::DuplicateIgnored
                }])
            }
            Some(_) => Err(AdapterError::Correlation),
            None => Err(AdapterError::Correlation),
        }
    }

    fn remember_response(&mut self, response: &Response, fingerprint: u64) {
        if self.completed.len() == COMPLETED_COMMANDS
            && let Some(oldest) = self.completed_order.pop_front()
        {
            self.completed.remove(&oldest);
        }
        self.completed.insert(
            response.id.clone(),
            CompletedResponse {
                command: response.command.clone(),
                success: response.success,
                payload_fingerprint: fingerprint,
            },
        );
        self.completed_order.push_back(response.id.clone());
    }
}
