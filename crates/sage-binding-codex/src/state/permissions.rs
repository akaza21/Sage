use sage_acp_core::{accepted, refused};
use sage_acp_protocol::{
    intent::AlwaysAllowScope,
    intent::user_input::{UserInputAnswer, UserInputAnswers, UserInputRequest},
    lifecycle::ServerRequestState,
    permissions::PermissionDecision,
};
use sage_core::limits::LIMITS;
use serde_json::{Value, json};

pub(crate) const ELICITATION_METHOD: &str = "mcpServer/elicitation/request";
pub(crate) const USER_INPUT_METHOD: &str = "item/tool/requestUserInput";
pub(crate) const ASYNC_USER_INPUT_TOOL: &str = "request_user_input_async";
const SKIPPED_ANSWER: &str = "I skipped this question. Go on without an answer.";

const FILE_CHANGES_AWAITING_APPROVAL_MAX: usize = 16;

use super::{
    AdapterError, CodexAdapter, ExternalKind, FilesToApprove, PermissionRegistration,
    ScopedExternalId, always, push_bounded,
};

const TEARDOWN: AdapterError = AdapterError::PermissionTeardownRequired;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PermissionRequest {
    pub(crate) id: String,
    pub(crate) fingerprint: u64,
    pub(crate) method: String,
    pub(crate) turn_id: String,
    pub(crate) item_id: String,
    pub(crate) response: Vec<u8>,
    pub(crate) state: ServerRequestState,
    pub(crate) form: Option<Box<UserInputRequest>>,
    pub(crate) requested_permissions: Option<Value>,
}

impl PermissionRequest {
    fn is_open(&self) -> bool {
        matches!(
            self.state,
            ServerRequestState::Received | ServerRequestState::Asked
        )
    }

    fn repeated(&self, request: &Self) -> Result<PermissionRegistration, AdapterError> {
        use ServerRequestState as State;
        let allowed = match self.state {
            State::AllowPending | State::AllowCommitted | State::ResolvedAllowed => true,
            State::ResponseQueued => self.response.is_empty(),
            _ => false,
        };
        if self.fingerprint != request.fingerprint
            || self.method != request.method
            || self.turn_id != request.turn_id
            || self.item_id != request.item_id
            || (!allowed && self.response != request.response)
        {
            return Err(TEARDOWN);
        }
        let declined = matches!(
            self.state,
            State::DeclineCommitted | State::ResponseQueued | State::ResolvedDeclined
        );
        Ok(if declined && !allowed {
            PermissionRegistration::DuplicateCommitted(self.response.clone())
        } else {
            PermissionRegistration::DuplicatePending
        })
    }

    fn allowed_result(&self, decision: &PermissionDecision) -> Result<Value, AdapterError> {
        let asks_user = self.method == USER_INPUT_METHOD || self.form.is_some();
        let choice = match decision {
            PermissionDecision::Answer(answers) if asks_user => {
                return Ok(match &self.form {
                    Some(form) => accepted(form, answers),
                    None => user_input_result(answers),
                });
            }
            PermissionDecision::AllowOnce if !asks_user => "accept",
            PermissionDecision::AllowAlways(scope) if !asks_user => {
                let offered = always::session_scope(&self.method);
                let matches = |offer: &AlwaysAllowScope| {
                    scope.as_ref().is_none_or(|scope| *scope == offer.id)
                };
                if !offered.as_slice().iter().any(matches) {
                    return Err(TEARDOWN);
                }
                "acceptForSession"
            }
            _ => return Err(TEARDOWN),
        };
        Ok(match self.method.as_str() {
            "item/permissions/requestApproval" => {
                let granted = self.requested_permissions.clone();
                json!({"permissions": granted.unwrap_or_else(|| json!({}))})
            }
            ELICITATION_METHOD => json!({"action": "accept", "content": {}}),
            _ => json!({"decision": choice}),
        })
    }

    fn response_with(&self, result: Value) -> Result<Vec<u8>, AdapterError> {
        let mut response: Value = serde_json::from_slice(&self.response).map_err(|_| TEARDOWN)?;
        let fields = response.as_object_mut().ok_or(TEARDOWN)?;
        fields.insert("result".into(), result);
        serde_json::to_vec(&response).map_err(|_| TEARDOWN)
    }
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
        let waiting = &mut self.files_awaiting_approval;
        waiting.retain(|(known, _)| *known != change);
        if let Some(files) = files {
            push_bounded(waiting, FILE_CHANGES_AWAITING_APPROVAL_MAX, (change, files));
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
        Ok((self.active_turn.as_ref())
            .filter(|_| self.asks_from_helper(thread))
            .map(|active| active.id.as_str().to_owned()))
    }

    pub(crate) fn register_permission_request(
        &mut self,
        request: PermissionRequest,
    ) -> Result<PermissionRegistration, AdapterError> {
        self.expect_turn(&request.turn_id)?;
        if let Some(existing) = (self.permission_requests.iter()).find(|one| one.id == request.id) {
            return existing.repeated(&request);
        }
        if self.permission_requests.len() >= LIMITS.queues.server_requests_per_session as usize {
            let settled = self.permission_requests.iter().position(|entry| {
                matches!(
                    entry.state,
                    ServerRequestState::ResolvedAllowed
                        | ServerRequestState::ResolvedDeclined
                        | ServerRequestState::Cancelled
                )
            });
            let Some(index) = settled else {
                return Ok(PermissionRegistration::CapExceeded);
            };
            self.permission_requests.swap_remove(index);
        }
        let external = self.scoped_in_turn(ExternalKind::Request, &request.turn_id, &request.id)?;
        self.permission_requests.push(request);
        Ok(PermissionRegistration::New(external))
    }

    fn permission_request(
        &mut self,
        request_id: &str,
    ) -> Result<&mut PermissionRequest, AdapterError> {
        (self.permission_requests.iter_mut())
            .find(|entry| entry.id == request_id)
            .ok_or(TEARDOWN)
    }

    fn open_permission(
        &mut self,
        request_id: &str,
    ) -> Result<&mut PermissionRequest, AdapterError> {
        let entry = self.permission_request(request_id)?;
        if entry.is_open() {
            Ok(entry)
        } else {
            Err(TEARDOWN)
        }
    }

    pub(crate) fn open_permissions(&self, turn_id: &str) -> Vec<String> {
        (self.permission_requests.iter())
            .filter(|entry| entry.turn_id == turn_id && entry.is_open())
            .map(|entry| entry.id.clone())
            .collect()
    }

    pub(crate) fn resolve_external_permission(
        &mut self,
        request_id: &str,
    ) -> Result<Option<(ScopedExternalId, ScopedExternalId)>, AdapterError> {
        let Ok(entry) = self.open_permission(request_id) else {
            return Ok(None);
        };
        entry.state = ServerRequestState::Cancelled;
        let turn_id = entry.turn_id.clone();
        Ok(Some((
            self.scoped_turn(&turn_id)?,
            self.scoped_in_turn(ExternalKind::Request, &turn_id, request_id)?,
        )))
    }

    pub(crate) fn advance_permission(
        &mut self,
        request_id: &str,
        next: ServerRequestState,
    ) -> Result<(), AdapterError> {
        let entry = self.permission_request(request_id)?;
        if entry.state == next {
            return Ok(());
        }
        if !entry.state.can_transition_to(next) {
            return Err(TEARDOWN);
        }
        entry.state = next;
        Ok(())
    }

    pub(crate) fn cancelled_permission_response(
        &mut self,
        request_id: &str,
    ) -> Result<Option<Vec<u8>>, AdapterError> {
        let entry = self.open_permission(request_id)?;
        Ok(if entry.method == ASYNC_USER_INPUT_TOOL {
            None
        } else if entry.form.is_some() {
            Some(entry.response_with(refused(false))?)
        } else {
            Some(entry.response.clone())
        })
    }

    pub(crate) fn resolve_pending_permission(
        &mut self,
        request_id: &str,
        decision: &PermissionDecision,
    ) -> Result<Option<(String, Vec<u8>, String)>, AdapterError> {
        let entry = self.open_permission(request_id)?;
        if let (ASYNC_USER_INPUT_TOOL, Some(asked)) = (entry.method.as_str(), &entry.form) {
            let (state, answers) = match decision {
                PermissionDecision::Answer(answers) => {
                    (ServerRequestState::AllowCommitted, answers.as_slice())
                }
                PermissionDecision::Deny(_) => (ServerRequestState::DeclinePending, &[][..]),
                _ => return Err(TEARDOWN),
            };
            entry.state = state;
            let message = async_answer_message(&entry.item_id, asked, answers);
            return Ok(Some((
                entry.id.clone(),
                message.into_bytes(),
                entry.method.clone(),
            )));
        }
        let bytes = match decision {
            PermissionDecision::Ask => {
                entry.state = ServerRequestState::Asked;
                return Ok(None);
            }
            PermissionDecision::Deny(_) => {
                entry.state = ServerRequestState::DeclinePending;
                entry.response.clone()
            }
            PermissionDecision::AllowOnce
            | PermissionDecision::AllowAlways(_)
            | PermissionDecision::Answer(_) => {
                let result = entry.allowed_result(decision)?;
                entry.state = ServerRequestState::AllowCommitted;
                let bytes = entry.response_with(result)?;
                entry.response.clear();
                bytes
            }
        };
        Ok(Some((entry.id.clone(), bytes, entry.method.clone())))
    }
}

fn user_input_result(answers: &UserInputAnswers) -> Value {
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
                json!({"answers": values}),
            )
        })
        .collect::<serde_json::Map<_, _>>();
    json!({"answers": answers})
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
        json!({
            "questionItemId": json!([ASYNC_USER_INPUT_TOOL, item, index]).to_string(),
            "question": question.question.as_str(),
            "answer": if given.is_empty() { SKIPPED_ANSWER } else { &given },
        })
    });
    let replies = Value::Array(replies.collect());
    format!("<send_user_message_question_reply>\n{replies}\n</send_user_message_question_reply>")
}
