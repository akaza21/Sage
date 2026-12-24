use sage_acp_core::{accepted, refused};
use sage_acp_protocol::{
    intent::user_input::{UserInputAnswer, UserInputAnswers, UserInputRequest},
    lifecycle::ServerRequestState,
    permissions::PermissionDecision,
};
use sage_core::limits::LIMITS;

pub(crate) const ELICITATION_METHOD: &str = "mcpServer/elicitation/request";
pub(crate) const USER_INPUT_METHOD: &str = "item/tool/requestUserInput";
pub(crate) const ASYNC_USER_INPUT_TOOL: &str = "request_user_input_async";
const SKIPPED_ANSWER: &str = "I skipped this question. Go on without an answer.";

const FILE_CHANGES_AWAITING_APPROVAL_MAX: usize = 16;

use super::{
    AdapterError, CodexAdapter, ExternalKind, FilesToApprove, PermissionRegistration, always,
};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PermissionRequestEntry {
    pub(super) id: String,
    pub(super) fingerprint: u64,
    pub(super) method: String,
    pub(super) turn_id: String,
    pub(super) item_id: String,
    pub(super) response: Vec<u8>,
    pub(super) state: ServerRequestState,
    pub(super) form: Option<Box<UserInputRequest>>,
    pub(super) requested_permissions: Option<serde_json::Value>,
}

pub(crate) struct PermissionRequestParams<'a> {
    pub request_id: &'a str,
    pub fingerprint: u64,
    pub method: &'a str,
    pub turn_id: &'a str,
    pub item_id: &'a str,
    pub response: &'a [u8],
    pub form: Option<Box<UserInputRequest>>,
    pub requested_permissions: Option<serde_json::Value>,
}

impl CodexAdapter {
    pub(crate) fn runs_without_sandbox(&self) -> bool {
        self.refuses_edits
    }

    pub(crate) fn note_files_awaiting_approval(
        &mut self,
        thread: &str,
        item: &str,
        files: Option<FilesToApprove>,
    ) {
        let change = (thread.to_owned(), item.to_owned());
        (self.files_awaiting_approval).retain(|(known, _)| *known != change);
        if let Some(files) = files {
            if self.files_awaiting_approval.len() == FILE_CHANGES_AWAITING_APPROVAL_MAX {
                self.files_awaiting_approval.remove(0);
            }
            self.files_awaiting_approval.push((change, files));
        }
    }

    pub(crate) fn files_awaiting_approval(
        &self,
        thread: &str,
        item: &str,
    ) -> Option<&FilesToApprove> {
        (self.files_awaiting_approval.iter())
            .find(|((of, id), _)| of == thread && id == item)
            .map(|(_, files)| files)
    }

    pub(crate) fn asks_from_helper(&self, thread: &str) -> bool {
        self.is_child_thread(thread) || self.is_bound_child_thread(thread)
    }

    pub(crate) fn turn_that_asks(
        &self,
        thread: &str,
        turn: &str,
    ) -> Result<Option<String>, AdapterError> {
        if self.expect_thread(thread).is_ok() {
            self.expect_turn(turn)?;
            return Ok(Some(turn.to_owned()));
        }
        Ok((self.active_turn_id.as_ref())
            .filter(|_| self.asks_from_helper(thread))
            .map(|active| active.as_str().to_owned()))
    }

    pub(crate) fn register_permission_request(
        &mut self,
        params: PermissionRequestParams<'_>,
    ) -> Result<PermissionRegistration, AdapterError> {
        let PermissionRequestParams {
            request_id,
            fingerprint,
            method,
            turn_id,
            item_id,
            response,
            form,
            requested_permissions,
        } = params;
        self.expect_turn(turn_id)?;
        if let Some(existing) = self
            .permission_requests
            .iter()
            .find(|entry| entry.id == request_id)
        {
            let allow_response_queued = existing.state == ServerRequestState::ResponseQueued
                && existing.response.is_empty();
            if existing.fingerprint != fingerprint
                || existing.method != method
                || existing.turn_id != turn_id
                || existing.item_id != item_id
                || (!allow_response_queued
                    && !matches!(
                        existing.state,
                        ServerRequestState::AllowPending
                            | ServerRequestState::AllowCommitted
                            | ServerRequestState::ResolvedAllowed
                    )
                    && existing.response != response)
            {
                return Err(AdapterError::PermissionTeardownRequired);
            }
            return Ok(match existing.state {
                ServerRequestState::Received
                | ServerRequestState::Asked
                | ServerRequestState::AllowPending
                | ServerRequestState::AllowCommitted
                | ServerRequestState::ResolvedAllowed => PermissionRegistration::DuplicatePending,
                ServerRequestState::ResponseQueued if allow_response_queued => {
                    PermissionRegistration::DuplicatePending
                }
                ServerRequestState::DeclinePending => PermissionRegistration::DuplicatePending,
                ServerRequestState::DeclineCommitted
                | ServerRequestState::ResponseQueued
                | ServerRequestState::ResolvedDeclined => {
                    PermissionRegistration::DuplicateCommitted(existing.response.clone())
                }
                ServerRequestState::Cancelled => PermissionRegistration::DuplicatePending,
            });
        }
        if self.permission_requests.len() >= LIMITS.queues.server_requests_per_session as usize {
            let Some(index) = self.permission_requests.iter().position(|entry| {
                matches!(
                    entry.state,
                    ServerRequestState::ResolvedAllowed
                        | ServerRequestState::ResolvedDeclined
                        | ServerRequestState::Cancelled
                )
            }) else {
                return Ok(PermissionRegistration::CapExceeded);
            };
            self.permission_requests.swap_remove(index);
        }
        let external = self.scoped_in_turn(ExternalKind::Request, turn_id, request_id)?;
        self.permission_requests.push(PermissionRequestEntry {
            id: request_id.to_owned(),
            fingerprint,
            method: method.to_owned(),
            turn_id: turn_id.to_owned(),
            item_id: item_id.to_owned(),
            response: response.to_vec(),
            state: ServerRequestState::Received,
            form,
            requested_permissions,
        });
        Ok(PermissionRegistration::New(external))
    }

    pub(crate) fn advance_permission(
        &mut self,
        request_id: &str,
        next: ServerRequestState,
    ) -> Result<(), AdapterError> {
        let entry = self
            .permission_requests
            .iter_mut()
            .find(|entry| entry.id == request_id)
            .ok_or(AdapterError::PermissionTeardownRequired)?;
        if entry.state == next {
            return Ok(());
        }
        if !entry.state.can_transition_to(next) {
            return Err(AdapterError::PermissionTeardownRequired);
        }
        entry.state = next;
        Ok(())
    }

    pub(crate) fn cancelled_permission_response(
        &self,
        request_id: &str,
    ) -> Result<Option<Vec<u8>>, AdapterError> {
        let entry = self
            .permission_requests
            .iter()
            .find(|entry| entry.id == request_id)
            .ok_or(AdapterError::PermissionTeardownRequired)?;
        if !matches!(
            entry.state,
            ServerRequestState::Received | ServerRequestState::Asked
        ) {
            return Err(AdapterError::PermissionTeardownRequired);
        }
        if entry.method == ASYNC_USER_INPUT_TOOL {
            return Ok(None);
        }
        if entry.form.is_some() {
            let mut value: serde_json::Value = serde_json::from_slice(&entry.response)
                .map_err(|_| AdapterError::PermissionTeardownRequired)?;
            value
                .as_object_mut()
                .ok_or(AdapterError::PermissionTeardownRequired)?
                .insert("result".into(), refused(false));
            return serde_json::to_vec(&value)
                .map(Some)
                .map_err(|_| AdapterError::PermissionTeardownRequired);
        }
        Ok(Some(entry.response.clone()))
    }

    pub(crate) fn resolve_pending_permission(
        &mut self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> Result<Option<(String, Vec<u8>, String)>, AdapterError> {
        let Some(entry) = self
            .permission_requests
            .iter_mut()
            .find(|entry| entry.id == request_id)
        else {
            return Err(AdapterError::PermissionTeardownRequired);
        };
        if !matches!(
            entry.state,
            ServerRequestState::Received | ServerRequestState::Asked
        ) {
            return Err(AdapterError::PermissionTeardownRequired);
        }
        if let (ASYNC_USER_INPUT_TOOL, Some(asked)) = (entry.method.as_str(), &entry.form) {
            let (state, answers) = match decision {
                PermissionDecision::Answer(answers) => {
                    (ServerRequestState::AllowCommitted, answers.as_slice())
                }
                PermissionDecision::Deny(_) => (ServerRequestState::DeclinePending, &[][..]),
                _ => return Err(AdapterError::PermissionTeardownRequired),
            };
            entry.state = state;
            let message = async_answer_message(&entry.item_id, asked, answers);
            return Ok(Some((
                entry.id.clone(),
                message.into_bytes(),
                entry.method.clone(),
            )));
        }
        let asks_user = entry.method == USER_INPUT_METHOD || entry.form.is_some();
        match decision {
            PermissionDecision::Ask => {
                entry.state = ServerRequestState::Asked;
                Ok(None)
            }
            PermissionDecision::AllowOnce
            | PermissionDecision::AllowAlways(_)
            | PermissionDecision::Answer(_) => {
                let accepted_decision = match decision {
                    PermissionDecision::AllowAlways(scope) => {
                        let offered = always::session_scope(&entry.method);
                        if !(offered.as_slice().iter())
                            .any(|offer| scope.as_ref().is_none_or(|scope| *scope == offer.id))
                        {
                            return Err(AdapterError::PermissionTeardownRequired);
                        }
                        "acceptForSession"
                    }
                    _ => "accept",
                };
                if asks_user != matches!(decision, PermissionDecision::Answer(_)) {
                    return Err(AdapterError::PermissionTeardownRequired);
                }
                entry.state = ServerRequestState::AllowPending;
                entry.state = ServerRequestState::AllowCommitted;
                let mut value: serde_json::Value = serde_json::from_slice(&entry.response)
                    .map_err(|_| AdapterError::PermissionTeardownRequired)?;
                let result = match decision {
                    PermissionDecision::Answer(answers) => match &entry.form {
                        Some(form) => accepted(form, answers),
                        None => user_input_result(answers),
                    },
                    _ if entry.method == "item/permissions/requestApproval" => {
                        let granted = entry
                            .requested_permissions
                            .clone()
                            .unwrap_or_else(|| serde_json::json!({}));
                        serde_json::json!({"permissions": granted})
                    }
                    _ if entry.method == ELICITATION_METHOD => {
                        serde_json::json!({"action": "accept", "content": {}})
                    }
                    _ => serde_json::json!({"decision": accepted_decision}),
                };
                value
                    .as_object_mut()
                    .ok_or(AdapterError::PermissionTeardownRequired)?
                    .insert("result".into(), result);
                let bytes = serde_json::to_vec(&value)
                    .map_err(|_| AdapterError::PermissionTeardownRequired)?;
                entry.response.clear();
                Ok(Some((entry.id.clone(), bytes, entry.method.clone())))
            }
            PermissionDecision::Deny(_) => {
                entry.state = ServerRequestState::DeclinePending;
                Ok(Some((
                    entry.id.clone(),
                    entry.response.clone(),
                    entry.method.clone(),
                )))
            }
        }
    }
}

fn user_input_result(answers: &UserInputAnswers) -> serde_json::Value {
    let answers = answers
        .as_slice()
        .iter()
        .map(|answer| {
            let mut values = Vec::with_capacity(2);
            if let Some(label) = &answer.selected_option {
                values.push(label.as_str().to_owned());
            }
            if let Some(text) = &answer.text {
                values.push(format!("user_note: {}", text.as_str().trim()));
            }
            (
                answer.question_id.as_str().to_owned(),
                serde_json::json!({"answers": values}),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    serde_json::json!({"answers": answers})
}

fn async_answer_message(
    item: &str,
    asked: &UserInputRequest,
    answers: &[UserInputAnswer],
) -> String {
    let replies = asked.questions.as_slice().iter().enumerate();
    let replies = replies.map(|(index, question)| {
        let given = answers
            .iter()
            .filter(|answer| answer.question_id == question.id);
        let given = given.flat_map(|answer| {
            let chosen = answer.selected_option.as_ref().map(|label| label.as_str());
            let typed = answer.text.as_ref().map(|text| text.as_str().trim());
            chosen.into_iter().chain(typed)
        });
        let given = given.collect::<Vec<_>>().join("\n");
        serde_json::json!({
            "questionItemId": serde_json::json!([ASYNC_USER_INPUT_TOOL, item, index]).to_string(),
            "question": question.question.as_str(),
            "answer": if given.is_empty() { SKIPPED_ANSWER } else { &given },
        })
    });
    let replies = serde_json::Value::Array(replies.collect());
    format!("<send_user_message_question_reply>\n{replies}\n</send_user_message_question_reply>")
}
