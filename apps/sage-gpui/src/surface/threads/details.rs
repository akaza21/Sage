use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::SharedString;
use sage_acp_service::SubthreadView;
use sage_core::text::clip_utf8;
use sage_ui_model::SubagentUiState;

use crate::shell::clean_search_snippet_markdown;
use crate::state::{ThreadRow, ThreadSummary, WorkbenchState};
use crate::ui::Status;

const MAX_LINE_BYTES: usize = 512;

pub(in crate::surface) struct ThreadDetails {
    summary: Arc<ThreadSummary>,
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
    fn new(summary: Arc<ThreadSummary>) -> Self {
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

pub(in crate::surface) fn refresh_details(
    details: &mut HashMap<String, Rc<ThreadDetails>>,
    shown: &[Arc<ThreadRow>],
    keep: impl Fn(&str) -> bool,
    state: &WorkbenchState,
) -> bool {
    details.retain(|id, _| keep(id) || shown.iter().any(|row| row.thread.thread_id == *id));
    let mut changed = false;
    for row in shown {
        let id = &row.thread.thread_id;
        if let Some(summary) = state.thread_summary(id)
            && (details.get(id)).is_none_or(|known| !Arc::ptr_eq(&known.summary, summary))
        {
            details.insert(id.clone(), Rc::new(ThreadDetails::new(summary.clone())));
            changed = true;
        }
    }
    changed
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

pub(super) fn one_line(text: &str) -> SharedString {
    let mut in_diagram = false;
    let is_read = |line: &&str| {
        if line.trim_start().starts_with("```") {
            in_diagram = !in_diagram && line.contains("mermaid");
        }
        !in_diagram
    };
    let text: Vec<_> = text.trim().lines().filter(is_read).collect();
    clean_search_snippet_markdown(clip_utf8(&text.join("\n"), MAX_LINE_BYTES)).into()
}
