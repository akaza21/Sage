//! Claude Code's task list as a plan. Since 2.1.268 it keeps its plan with
//! `TaskCreate`, `TaskUpdate` and `TaskList` (`TodoWrite` only when tasks are
//! turned off). Each call changes one task, so Sage keeps the list and shows
//! the whole of it as the plan after every change Claude Code confirms.

use std::collections::BTreeMap;

use serde_json::Value;

use sage_acp_protocol::intent::{NormalizedPlanEntry, NormalizedPlanState};

use crate::acp::bindings::standard_acp::sanitize::normalized_label_text;

use super::{BridgeEvent, Inbound, SdkBridge, notices::clip};

/// Tasks one plan shows; a task past it is not listed.
const MAX_TASKS: usize = 128;
/// Task calls awaiting their result; past it a call changes nothing.
const MAX_PENDING: usize = 32;
const LABEL_BYTES: usize = 512;
const ID_BYTES: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Task {
    id: String,
    subject: String,
    active_form: Option<String>,
    status: NormalizedPlanState,
}

#[derive(Debug, Clone, PartialEq)]
enum Call {
    Create {
        subject: String,
        active_form: Option<String>,
    },
    Update {
        id: String,
        subject: Option<String>,
        active_form: Option<String>,
        status: Option<NormalizedPlanState>,
        delete: bool,
    },
    List,
}

#[derive(Debug, Default)]
pub(super) struct TaskPlan {
    tasks: Vec<Task>,
    pending: BTreeMap<String, Call>,
}

fn status(value: Option<&str>) -> Option<NormalizedPlanState> {
    match value? {
        "pending" => Some(NormalizedPlanState::Pending),
        "in_progress" => Some(NormalizedPlanState::InProgress),
        "completed" => Some(NormalizedPlanState::Completed),
        "failed" => Some(NormalizedPlanState::Failed),
        "skipped" => Some(NormalizedPlanState::Skipped),
        _ => None,
    }
}

fn text(value: &Value, key: &str, max: usize) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(|text| clip(text, max))
}

impl TaskPlan {
    /// Whether `name` is a task tool; its call is remembered until its result.
    fn begin(&mut self, id: &str, name: &str, input: &Value) -> bool {
        let call = match name {
            "TaskCreate" => Call::Create {
                subject: text(input, "subject", LABEL_BYTES).unwrap_or_default(),
                active_form: text(input, "activeForm", LABEL_BYTES),
            },
            "TaskUpdate" => {
                let Some(task) = text(input, "taskId", ID_BYTES) else {
                    return true;
                };
                let raw = input.get("status").and_then(Value::as_str);
                Call::Update {
                    id: task,
                    subject: text(input, "subject", LABEL_BYTES),
                    active_form: text(input, "activeForm", LABEL_BYTES),
                    status: status(raw),
                    delete: raw == Some("deleted"),
                }
            }
            "TaskList" => Call::List,
            // Reading one task changes nothing.
            "TaskGet" => return true,
            _ => return false,
        };
        if self.pending.len() < MAX_PENDING {
            self.pending.insert(id.to_owned(), call);
        }
        true
    }

    /// Applies a task call's confirmed result; true when the list changed.
    fn settle(&mut self, id: &str, failed: bool, output: Option<&Value>) -> bool {
        let Some(call) = self.pending.remove(id) else {
            return false;
        };
        if failed {
            return false;
        }
        match call {
            Call::Create {
                subject,
                active_form,
            } => {
                let task = output.and_then(|output| output.get("task"));
                let Some(task_id) = task.and_then(|task| text(task, "id", ID_BYTES)) else {
                    return false;
                };
                if self.tasks.len() >= MAX_TASKS || self.tasks.iter().any(|t| t.id == task_id) {
                    return false;
                }
                let subject = task
                    .and_then(|task| text(task, "subject", LABEL_BYTES))
                    .unwrap_or(subject);
                self.tasks.push(Task {
                    id: task_id,
                    subject,
                    active_form,
                    status: NormalizedPlanState::Pending,
                });
                true
            }
            Call::Update {
                id,
                subject,
                active_form,
                status,
                delete,
            } => {
                if output.and_then(|output| output.get("success")) == Some(&Value::Bool(false)) {
                    return false;
                }
                let Some(index) = self.tasks.iter().position(|task| task.id == id) else {
                    return false;
                };
                if delete {
                    self.tasks.remove(index);
                    return true;
                }
                let task = &mut self.tasks[index];
                if let Some(subject) = subject {
                    task.subject = subject;
                }
                if active_form.is_some() {
                    task.active_form = active_form;
                }
                if let Some(status) = status {
                    task.status = status;
                }
                true
            }
            Call::List => {
                let Some(listed) = output
                    .and_then(|output| output.get("tasks"))
                    .and_then(Value::as_array)
                else {
                    return false;
                };
                let previous = std::mem::take(&mut self.tasks);
                for entry in listed.iter().take(MAX_TASKS) {
                    let (Some(id), Some(subject)) = (
                        text(entry, "id", ID_BYTES),
                        text(entry, "subject", LABEL_BYTES),
                    ) else {
                        continue;
                    };
                    let active_form = previous
                        .iter()
                        .find(|task| task.id == id)
                        .and_then(|task| task.active_form.clone());
                    self.tasks.push(Task {
                        id,
                        subject,
                        active_form,
                        status: status(entry.get("status").and_then(Value::as_str))
                            .unwrap_or(NormalizedPlanState::Pending),
                    });
                }
                previous != self.tasks
            }
        }
    }

    fn entries(&self) -> Vec<NormalizedPlanEntry> {
        self.tasks
            .iter()
            .filter_map(|task| {
                let content = match (&task.active_form, task.status) {
                    (Some(active), NormalizedPlanState::InProgress) => active,
                    _ => &task.subject,
                };
                let label = normalized_label_text::<512>("planEntry", content).ok()?;
                Some(NormalizedPlanEntry {
                    label,
                    state: task.status,
                })
            })
            .collect()
    }
}

impl SdkBridge {
    /// A task tool's call: no row of its own, the plan shows it.
    pub(super) fn task_call(&mut self, id: &str, name: &str, input: &Value) -> bool {
        self.task_plan.begin(id, name, input)
    }

    /// A task tool's result; the plan is shown again when the list changed.
    pub(super) fn task_result(
        &mut self,
        id: &str,
        failed: bool,
        output: Option<&Value>,
        inbound: &mut Inbound,
    ) -> bool {
        if !self.task_plan.pending.contains_key(id) {
            return false;
        }
        if self.task_plan.settle(id, failed, output) {
            inbound
                .events
                .push(BridgeEvent::Plan(self.task_plan.entries()));
        }
        true
    }
}

#[cfg(test)]
#[path = "task_plan_tests.rs"]
mod tests;
