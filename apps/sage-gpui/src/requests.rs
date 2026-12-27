mod choices;
mod number_keys;
mod text_box;

use std::collections::HashMap;
use std::time::Duration;

use gpui::{ScrollHandle, px};
use sage_acp_protocol::intent::ToolCategory;
use sage_acp_protocol::intent::user_input::{UserInputQuestion, UserInputRequest};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::{ItemContent, OpenRequest};
use sage_core::text::clip_utf8;
use sage_host_protocol::id::HostId;
use sage_ui_model::HarnessMark;

use crate::agent::chat_pane::approval::{
    ApprovalOptionSpec, build_approval_options_for_request, build_user_input_answers,
    deny_with_instruction, extract_plan_markdown_body, hides_part, is_plan_approval_card,
};
use crate::shell::{MAX_LINE_BYTES, display_chat_title, first_line};
use crate::state::{WorkbenchState, resolve_harness_id_for_binding};

pub(crate) use self::choices::{
    ChoiceMark, change_lines, choice_colors, choice_row, choice_surface, confirm_badge,
    is_file_change, line_sign, request_text, tick,
};
pub(crate) use self::number_keys::{NumberKeys, answer_tick};
pub(crate) use self::text_box::RequestTextBox;

pub(crate) const IGNORE_ANSWERS: Duration = Duration::from_millis(350);
pub(crate) const SHOW_TICK: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, PartialEq)]
pub struct RequestChoice {
    pub name: String,
    pub label: String,
    pub detail: String,
    pub decision: PermissionDecision,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RequestCard {
    pub host_id: HostId,
    pub title: String,
    pub project: Option<String>,
    pub mark: HarnessMark,
    pub question: String,
    pub context: String,
    pub context_is_code: bool,
    pub context_is_change: bool,
    pub is_plan: bool,
    pub choices: Vec<RequestChoice>,
    pub suggests_first: bool,
    pub takes_reply: bool,
}

impl RequestCard {
    pub fn line(&self) -> String {
        let asked = if self.is_plan {
            first_line(&self.context)
        } else {
            let text = notes_beside(self.context.trim());
            let line = clip_utf8(text.lines().next().unwrap_or_default(), MAX_LINE_BYTES);
            let more = if line.len() < text.len() { " …" } else { "" };
            format!("{}{more}", line.trim_end())
        };
        if !self.takes_reply || asked.is_empty() {
            return self.question.clone();
        }
        format!("{}: {asked}", self.question)
    }

    pub fn new(state: &WorkbenchState, request: &OpenRequest) -> Option<Self> {
        let host_id = state.open_request_host(request.request_id.as_str());
        Self::new_for_host(
            state,
            host_id.unwrap_or_else(|| state.active_host_id()),
            request,
        )
    }

    pub fn new_for_host(
        state: &WorkbenchState,
        host_id: HostId,
        request: &OpenRequest,
    ) -> Option<Self> {
        let ItemContent::PermissionRequest {
            label,
            summary,
            offered_option_kinds,
            always_allow_scopes,
            category,
            reason,
            user_input,
            is_plan_approval,
            ..
        } = &request.item.content
        else {
            return None;
        };
        let (label, summary) = (label.as_str().trim(), summary.as_str().trim());
        let bg = (host_id != state.active_host_id())
            .then(|| state.hosts.workspaces.get(&host_id))
            .flatten();
        let harnesses = bg.map_or(state.harnesses.as_slice(), |w| w.harnesses.as_slice());
        let projects = bg.map_or(state.projects.as_slice(), |w| w.projects.as_slice());
        let harness = resolve_harness_id_for_binding(harnesses, &request.binding_id)
            .and_then(|id| harnesses.iter().find(|h| h.id == id));
        let title = if bg.is_some() {
            projects
                .iter()
                .flat_map(|p| p.rail_chats.iter())
                .find(|c| c.id == request.thread_chat_id.as_str())
                .map(|c| c.title.as_str())
                .filter(|t| display_chat_title(t) != "New chat")
                .unwrap_or(&request.thread_title)
        } else {
            state
                .chat_title(request.thread_chat_id.as_str())
                .unwrap_or(&request.thread_title)
        };
        let project = projects
            .iter()
            .find(|project| project.id == request.item.project_id.as_str());
        let mut card = Self {
            host_id,
            title: display_chat_title(title),
            project: project.map(|project| project.name.clone()),
            mark: HarnessMark::from_harness(
                harness.and_then(|h| h.brand),
                harness.map_or(request.binding_id.as_str(), |h| h.name.as_str()),
                harness.map(|h| h.id.as_str()),
            ),
            question: String::new(),
            context: String::new(),
            context_is_code: false,
            context_is_change: false,
            is_plan: false,
            choices: Vec::new(),
            suggests_first: true,
            takes_reply: true,
        };
        if let Some(input) = user_input
            .as_deref()
            .filter(|input| !input.is_confirmation())
        {
            card.ask(input, label, summary);
            if let Some(reason) = reason.as_ref().map(|reason| reason.as_str().trim()) {
                let asks = [reason, card.context.as_str()];
                card.context = asks.join("\n").trim_end().to_owned();
            }
            return Some(card);
        }
        let is_plan = is_plan_approval_card(*is_plan_approval, summary);
        let confirms = user_input
            .as_deref()
            .and_then(|input| input.questions.as_slice().first());
        card.question = match confirms.map(|q| q.question.as_str().trim()) {
            Some(question) if !question.is_empty() => question.to_owned(),
            _ if is_plan => "Review plan".to_owned(),
            _ if label.is_empty() => "Allow this action?".to_owned(),
            _ => label.to_owned(),
        };
        let context = match reason.as_ref().map(|reason| reason.as_str().trim()) {
            _ if is_plan => extract_plan_markdown_body(summary),
            Some(reason) if summary.is_empty() => reason,
            _ => summary,
        };
        if context != card.question {
            card.context = context.to_owned();
        }
        let hidden = hides_part(summary, *category);
        card.is_plan = is_plan;
        card.context_is_code = *category == ToolCategory::Execute && !hidden;
        card.context_is_change = is_file_change(*category);
        card.suggests_first = !hidden;
        card.choices = build_approval_options_for_request(
            offered_option_kinds.as_ref().map(|kinds| kinds.as_slice()),
            always_allow_scopes.as_slice(),
            *is_plan_approval,
        )
        .into_iter()
        .map(RequestChoice::from)
        .collect();
        Some(card)
    }

    fn ask(&mut self, input: &UserInputRequest, label: &str, summary: &str) {
        let first = input.questions.as_slice().first();
        self.question = [
            first.map_or("", |q| q.question.as_str().trim()),
            first.map_or("", |q| q.header.as_str().trim()),
            summary,
            label,
        ]
        .into_iter()
        .find(|text| !text.is_empty())
        .unwrap_or("Question from agent")
        .to_owned();
        let Some(question) = single_question(input) else {
            self.context = match (&input.url, input.questions.as_slice().len()) {
                (Some(url), _) => format!("Asks to open {}.", url.host.as_str()),
                (None, 2..) => "Asks several questions.".to_owned(),
                _ => String::new(),
            };
            self.choices = vec![RequestChoice {
                name: "deny".to_owned(),
                label: "Dismiss".to_owned(),
                detail: String::new(),
                decision: PermissionDecision::DENY,
            }];
            self.suggests_first = false;
            self.takes_reply = false;
            return;
        };
        self.choices = question_choices(input, question);
    }
}

impl From<ApprovalOptionSpec> for RequestChoice {
    fn from(option: ApprovalOptionSpec) -> Self {
        Self {
            name: option.suffix,
            label: option.label,
            detail: String::new(),
            decision: option.decision,
        }
    }
}

pub(crate) fn question_choices(
    input: &UserInputRequest,
    question: &UserInputQuestion,
) -> Vec<RequestChoice> {
    let options = question.options.iter().flat_map(|o| o.as_slice());
    options
        .enumerate()
        .filter_map(|(index, option)| {
            let picked = vec![option.label.as_str().to_owned()];
            let picked = HashMap::from([(question.id.as_str().to_owned(), picked)]);
            let answers = build_user_input_answers(input, &picked, &HashMap::new()).ok()?;
            Some(RequestChoice {
                name: format!("answer-{index}"),
                label: option.label.as_str().to_owned(),
                detail: option.description.as_str().to_owned(),
                decision: PermissionDecision::Answer(answers),
            })
        })
        .collect()
}

pub(crate) fn single_question(input: &UserInputRequest) -> Option<&UserInputQuestion> {
    match input.questions.as_slice() {
        [question] if input.url.is_none() && !question.secret && !question.multi_select => {
            Some(question)
        }
        _ => None,
    }
}

pub(crate) fn notes_beside(command: &str) -> String {
    ["(cwd: ", "(network: ", "(runs without a sandbox)"]
        .iter()
        .fold(command.to_owned(), |text, note| {
            text.replace(&format!("\n{note}"), &format!(" {note}"))
        })
}

pub(crate) fn offered(
    choices: &[RequestChoice],
    hides_text: bool,
) -> impl Iterator<Item = Option<&RequestChoice>> {
    let seen = move |choice: &&RequestChoice| !hides_text || !allows(&choice.decision);
    let show_all = hides_text.then_some(None);
    show_all
        .into_iter()
        .chain(choices.iter().filter(seen).map(Some))
}

pub(crate) fn is_cut(text_box: &ScrollHandle) -> bool {
    text_box.max_offset().y > px(1.0)
}

pub(crate) fn allows(decision: &PermissionDecision) -> bool {
    matches!(
        decision,
        PermissionDecision::AllowOnce | PermissionDecision::AllowAlways(_)
    )
}

pub(crate) const fn lasts(decision: &PermissionDecision) -> bool {
    matches!(decision, PermissionDecision::AllowAlways(_))
}

pub fn typed_answer(
    request: &OpenRequest,
    text: &str,
) -> Result<(PermissionDecision, Option<String>), String> {
    let text = text.trim();
    let ItemContent::PermissionRequest {
        accepts_deny_reason,
        user_input,
        ..
    } = &request.item.content
    else {
        return Err("This request can't be answered here.".to_owned());
    };
    if let Some(input) = user_input
        .as_deref()
        .filter(|input| !input.is_confirmation())
        && let Some(question) = single_question(input)
        && (question.options.is_none() || question.allows_other)
    {
        let typed = HashMap::from([(question.id.as_str().to_owned(), text.to_owned())]);
        let answers = build_user_input_answers(input, &HashMap::new(), &typed)?;
        return Ok((PermissionDecision::Answer(answers), None));
    }
    Ok(deny_with_instruction(*accepts_deny_reason, text.to_owned()))
}
