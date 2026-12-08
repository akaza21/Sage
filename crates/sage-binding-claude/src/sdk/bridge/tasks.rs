use std::collections::VecDeque;

use serde_json::Value;

use super::notices::{TASK_PREFIX, activity, activity_with_command, clip};
use super::{Inbound, SdkBridge};
use sage_acp_protocol::intent::session_event::{
    SESSION_ACTIVITY_COMMAND_LINE_BYTES, SESSION_ACTIVITY_LABEL_BYTES, SessionActivityState,
};

const BACKGROUND_TASK: &str = "backgroundTask";
const SUBAGENT: &str = "subagent";
const TRACKED_TASKS: usize = 64;
const ID_BYTES: usize = 256;

#[derive(Debug, Clone)]
struct Task {
    id: String,
    background: bool,
    subagent: bool,
    label: Option<String>,
    command_line: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct Tasks {
    seen: VecDeque<Task>,
    ended: Option<String>,
    own_runs: u64,
}

impl Tasks {
    fn background(&mut self, id: &str, sdk: &Value) -> Option<Task> {
        let bool_field = |key: &str| {
            sdk.get(key)
                .or_else(|| sdk["patch"].get(key))
                .and_then(Value::as_bool)
        };
        if bool_field("ambient") == Some(true) || bool_field("skip_transcript") == Some(true) {
            return None;
        }
        let text = |key: &str| {
            sdk.get(key)
                .or_else(|| sdk["patch"].get(key))
                .and_then(Value::as_str)
        };
        let flag = bool_field("is_backgrounded");
        let id = clip(id, ID_BYTES);
        let last = sdk.get("subtype").and_then(Value::as_str) == Some("task_notification");
        let index = match self.seen.iter().position(|task| task.id == id) {
            Some(index) => index,
            None if last => return None,
            None => {
                if self.seen.len() == TRACKED_TASKS {
                    let oldest = self.seen.iter().position(|task| !task.background);
                    self.seen.remove(oldest.unwrap_or(0));
                }
                self.seen.push_back(Task {
                    id,
                    background: flag != Some(false),
                    subagent: false,
                    label: None,
                    command_line: None,
                });
                self.seen.len() - 1
            }
        };
        let task = &mut self.seen[index];
        task.background |= flag == Some(true);
        task.subagent |= text("subagent_type").is_some();
        if let Some(description) = text("description") {
            task.label = Some(clip(description, SESSION_ACTIVITY_LABEL_BYTES));
        }
        if let Some(command) = text("command").or_else(|| text("cmd")) {
            task.command_line = Some(clip(command, SESSION_ACTIVITY_COMMAND_LINE_BYTES));
        }
        let task = if last {
            self.seen.remove(index)?
        } else {
            self.seen[index].clone()
        };
        task.background.then_some(task)
    }
}

impl SdkBridge {
    pub(super) fn task(&mut self, sdk: &Value, inbound: &mut Inbound) {
        let field = |key: &str| sdk.get(key).and_then(Value::as_str);
        let Some(id) = field("task_id") else {
            return;
        };
        let Some(task) = self.tasks.background(id, sdk) else {
            return;
        };
        let label = task.label.as_deref().unwrap_or("Background task");
        let status = field("status").or_else(|| sdk["patch"].get("status").and_then(Value::as_str));
        let state = match status {
            Some("completed") => SessionActivityState::Completed,
            Some("failed") => SessionActivityState::Failed,
            Some("stopped" | "killed") => SessionActivityState::Cancelled,
            _ if field("subtype") == Some("task_notification") => SessionActivityState::Completed,
            _ => SessionActivityState::Running,
        };
        let progress = field("summary")
            .map(str::to_owned)
            .or_else(|| field("last_tool_name").map(|tool| format!("Using {tool}")))
            .or_else(|| {
                sdk["patch"]
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });
        if matches!(
            state,
            SessionActivityState::Completed | SessionActivityState::Failed
        ) {
            self.tasks.ended = Some(label.to_owned());
        }
        let kind = if task.subagent {
            SUBAGENT
        } else {
            BACKGROUND_TASK
        };
        let id = format!("{TASK_PREFIX}{id}");
        if let Some(path) = field("output_file").map(std::path::PathBuf::from)
            && let Some(identity) = sage_acp_core::file_identity(&path)
        {
            sage_acp_core::remember(
                &self.session_id,
                &id,
                sage_acp_core::OutputSource::File { path, identity },
            );
        }
        activity_with_command(
            inbound,
            &id,
            kind,
            label,
            state,
            progress.as_deref(),
            task.command_line.as_deref(),
        );
    }

    pub(super) fn run_started(&mut self, own: bool, inbound: &mut Inbound) {
        let ended = self.tasks.ended.take();
        if !own {
            return;
        }
        self.tasks.own_runs += 1;
        let label = match ended {
            Some(task) => format!("Background task finished: {task}"),
            None => "Claude Code started this turn on its own".to_owned(),
        };
        let id = format!("run:{}", self.tasks.own_runs);
        let state = SessionActivityState::Completed;
        activity(inbound, &id, "harnessRun", &label, state, None);
    }
}

impl Drop for SdkBridge {
    fn drop(&mut self) {
        sage_acp_core::forget_session(&self.session_id);
    }
}

#[cfg(test)]
#[path = "tasks_tests.rs"]
mod tests;
