use std::sync::Arc;

use gpui::SharedString;
use sage_acp_service::SubthreadView;
use sage_acp_store::{ItemContent, OpenRequest};
use sage_core::text::clip_utf8;
use sage_ui_model::SubagentUiState;

use crate::shell::clean_search_snippet_markdown;
use crate::state::ThreadSummary;
use crate::ui::Status;

const MAX_LINE_BYTES: usize = 512;

pub(in crate::surface) struct ThreadDetails {
    pub(in crate::surface) summary: Arc<ThreadSummary>,
    pub(super) result: Option<SharedString>,
    pub(super) subagents: Vec<SubagentLine>,
}

pub(super) struct SubagentLine {
    pub(super) id: String,
    pub(super) name: SharedString,
    pub(super) update: SharedString,
    pub(super) status: Status,
    pub(super) updated_at: i64,
    pub(super) delegated: Option<SubthreadView>,
}

impl ThreadDetails {
    pub(in crate::surface) fn new(summary: Arc<ThreadSummary>) -> Self {
        let delegated = summary.delegated_subagents.iter().map(|agent| {
            let state = SubagentUiState::from_sagerun(
                agent.state.as_str(),
                agent.wait_reason.map(|reason| reason.as_str()),
            );
            SubagentLine {
                id: agent.subthread_id.clone(),
                name: agent.title.clone().into(),
                update: one_line(state_reason(agent).unwrap_or(&agent.role)),
                status: Status::of_subagent(state),
                updated_at: agent.updated_at,
                delegated: Some(agent.clone()),
            }
        });
        let native = summary.native_subagents.iter().map(|agent| SubagentLine {
            id: agent.item_id.clone(),
            name: agent.label.clone().into(),
            update: agent.model.clone().unwrap_or_default().into(),
            status: Status::of_subagent(agent.state),
            updated_at: agent.updated_at,
            delegated: None,
        });
        Self {
            subagents: delegated.chain(native).collect(),
            result: summary.result.as_ref().map(|result| one_line(&result.text)),
            summary,
        }
    }
}

pub(super) fn open_question(requests: &[OpenRequest], chat_ids: &[String]) -> Option<SharedString> {
    let request = requests.iter().find(|request| {
        chat_ids
            .iter()
            .any(|id| id == request.item.chat_id.as_str() || id == request.thread_chat_id.as_str())
    })?;
    let ItemContent::PermissionRequest { label, summary, .. } = &request.item.content else {
        return None;
    };
    let text = [summary.as_str(), label.as_str()]
        .into_iter()
        .find(|text| !text.trim().is_empty())?;
    Some(one_line(text))
}

fn state_reason(agent: &SubthreadView) -> Option<&str> {
    match agent.state_reason.as_deref()? {
        "appClosed" => Some("Interrupted when Sage closed"),
        "bindingMissing" => Some("The agent is no longer set up"),
        "harnessExited" => Some("The agent stopped unexpectedly"),
        "timeout" => Some("Ran out of time"),
        reason => reason.contains(' ').then_some(reason),
    }
}

fn one_line(text: &str) -> SharedString {
    clean_search_snippet_markdown(clip_utf8(text.trim(), MAX_LINE_BYTES)).into()
}
