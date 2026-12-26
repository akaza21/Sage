use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};

use super::payload::{parse_model, parse_models, parse_state, parse_thinking_levels};
use super::*;
use sage_acp_core::MessageFields;

impl PiTranslator {
    pub(super) fn ingest_response(
        &mut self,
        response: Response,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        let digest = BuildHasherDefault::<DefaultHasher>::default()
            .hash_one((response.success, &response.data));
        let Some(pending) = self.pending.remove(&response.id) else {
            return self.repeated_response(&response, digest);
        };
        let request = pending.request;
        if response.command != request.command() {
            if matches!(request, Request::State | Request::Models) {
                self.reset_initialization();
            }
            return Err(AdapterError::Correlation);
        }
        self.answered.truncate(KNOWN_REPLIES - 1);
        self.answered.push_front(Answered {
            id: response.id.clone(),
            command: request.command(),
            digest,
        });
        let late = pending.turn_command.is_some()
            && pending.turn_command.as_ref() != self.running().map(|turn| &turn.prompt_command_id);
        if late || pending.closed || (request.is_config() && self.denied()) {
            return Ok(vec![AdapterOutput::LateIgnored]);
        }
        let Response {
            id: command_id,
            success,
            data,
            ..
        } = response;
        Ok(vec![match request {
            command if command.is_native() => AdapterOutput::NativeReply {
                command_id,
                command,
                data: success.then_some(data),
            },
            Request::Configuration => (success.then(|| parse_state(&data).ok()).flatten()).map_or(
                AdapterOutput::ConfigurationChanged,
                AdapterOutput::Configuration,
            ),
            Request::ConfigurationModels => (success.then(|| parse_models(&data).ok()).flatten())
                .map_or(AdapterOutput::ConfigurationChanged, AdapterOutput::Models),
            Request::Commands if success => AdapterOutput::Commands(data["commands"].clone()),
            Request::Commands => AdapterOutput::Commands(serde_json::json!([])),
            Request::Steer => AdapterOutput::SteerResolved {
                accepted: success && !self.denied(),
                command_id,
            },
            Request::ClearQueue => AdapterOutput::Absorbed,
            request if !success => {
                return self.request_failed(&request, command_id, response.error.as_deref());
            }
            Request::State | Request::Models => {
                let parsed = if request == Request::State {
                    parse_state(&data).map(AdapterOutput::State)
                } else {
                    parse_models(&data).map(AdapterOutput::Models)
                };
                let read = parsed.inspect_err(|_| self.reset_initialization())?;
                let initialized = self.finish_initialization(&command_id);
                return Ok(std::iter::once(read).chain(initialized).collect());
            }
            Request::SetModel => AdapterOutput::ModelSelected(parse_model(&data)?),
            Request::ThinkingLevels => AdapterOutput::ThinkingLevels(parse_thinking_levels(&data)?),
            Request::SetThinkingLevel(level) => AdapterOutput::ThinkingSelected(level),
            Request::SetAutoCompaction(enabled) => AdapterOutput::AutoCompactionSelected(enabled),
            Request::NewSession => {
                let id = parse_state(&data)?
                    .session_key()
                    .ok_or(AdapterError::Malformed)?;
                validate_id("session ID", &id)?;
                self.active = None;
                AdapterOutput::SessionOpened(id)
            }
            Request::Resume(_) if data.flag("cancelled") == Some(true) => AdapterOutput::Error {
                command_id,
                code: "session_switch_cancelled",
                message: None,
            },
            Request::Resume(id) => {
                self.active = None;
                AdapterOutput::SessionOpened(id)
            }
            Request::Abort => {
                self.turn()?.lifecycle.resolve_abort(true);
                AdapterOutput::CommandAccepted { command: "abort" }
            }
            request => {
                let handled =
                    request == Request::Compact || data.text("disposition") == Some("handled");
                if self.turn()?.lifecycle.acknowledged(true, handled)? {
                    return self.finish_turn(TerminalOutcome::Completed);
                }
                AdapterOutput::CommandAccepted { command: "prompt" }
            }
        }])
    }

    fn turn(&mut self) -> Result<&mut ActiveTurn, AdapterError> {
        self.active.as_mut().ok_or(AdapterError::StaleIntent)
    }

    fn request_failed(
        &mut self,
        request: &Request,
        command_id: String,
        error: Option<&str>,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        if request.is_setting() {
            return Err(AdapterError::ConfigMutationRejected);
        }
        let message = error.and_then(super::events::failure_text);
        let explained = *request == Request::Compact
            && (self.active.as_ref()).is_some_and(|turn| turn.compaction_failure_shown);
        let mut output = Vec::new();
        if !explained {
            output.push(AdapterOutput::Error {
                command_id,
                code: "command_failed",
                message: message.clone(),
            });
        }
        match request {
            Request::Prompt | Request::Compact => {
                if self.turn()?.lifecycle.acknowledged(false, false)? {
                    let mut settled = self.finish_turn(TerminalOutcome::Failed)?;
                    if message.is_some()
                        && let Some(end) = settled.iter().position(|output| {
                            matches!(
                                output,
                                AdapterOutput::TurnTerminal {
                                    outcome: TerminalOutcome::Failed,
                                    ..
                                }
                            )
                        })
                    {
                        settled.insert(end, AdapterOutput::FailureDetail { message });
                    }
                    output.extend(settled);
                }
            }
            Request::Abort => self.turn()?.lifecycle.resolve_abort(false),
            Request::State | Request::Models => self.reset_initialization(),
            _ => {}
        }
        Ok(output)
    }

    fn finish_initialization(&mut self, id: &str) -> Option<AdapterOutput> {
        let ids = self.initialization.as_ref()?;
        if ids.iter().all(|known| known != id) || ids.iter().any(|id| self.pending.contains_key(id))
        {
            return None;
        }
        self.initialization = None;
        Some(AdapterOutput::Initialized)
    }

    pub(super) fn reset_initialization(&mut self) {
        for id in self.initialization.take().into_iter().flatten() {
            self.pending.remove(&id);
        }
    }

    fn repeated_response(
        &self,
        response: &Response,
        digest: u64,
    ) -> Result<Vec<AdapterOutput>, AdapterError> {
        let known = self
            .answered
            .iter()
            .position(|reply| reply.id == response.id)
            .ok_or(AdapterError::Correlation)?;
        if known >= COMPARED_REPLIES {
            return Ok(vec![AdapterOutput::DuplicateIgnored]);
        }
        let reply = &self.answered[known];
        if reply.command != response.command || reply.digest != digest {
            return Err(AdapterError::Correlation);
        }
        let closed = self.active.is_some()
            && (self.running().is_none() || self.denied())
            && matches!(
                reply.command,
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
}
