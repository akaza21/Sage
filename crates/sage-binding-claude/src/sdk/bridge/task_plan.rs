use std::collections::BTreeMap;

use serde_json::Value;

use sage_acp_protocol::intent::{MAX_PLAN_ENTRIES, NormalizedPlanEntry, NormalizedPlanState};

use sage_acp_core::MessageFields;

use super::{BridgeEvent, Inbound, SdkBridge, notices::clip};
use crate::sdk::tools_result::{plan_entry, plan_state};

const MAX_PENDING: usize = 32;
const LABEL_BYTES: usize = 512;
const ID_BYTES: usize = 64;

#[derive(Debug, PartialEq, Eq)]
struct Task {
    id: String,
    subject: String,
    active_form: Option<String>,
    status: NormalizedPlanState,
}

#[derive(Debug)]
enum Call {
    Create(Changes),
    Update(String, Changes),
    Delete(String),
    List,
}

#[derive(Debug)]
struct Changes {
    subject: Option<String>,
    active_form: Option<String>,
    status: Option<NormalizedPlanState>,
}

#[derive(Debug, Default)]
pub(super) struct TaskPlan {
    tasks: Vec<Task>,
    pending: BTreeMap<String, Call>,
}

fn text(value: &Value, key: &str, max: usize) -> Option<String> {
    value
        .text(key)
        .filter(|text| !text.trim().is_empty())
        .map(|text| clip(text, max))
}

impl TaskPlan {
    fn begin(&mut self, id: &str, name: &str, input: &Value) -> bool {
        let changes = || Changes {
            subject: text(input, "subject", LABEL_BYTES),
            active_form: text(input, "activeForm", LABEL_BYTES),
            status: input.text("status").and_then(plan_state),
        };
        let call = match name {
            "TaskCreate" => Call::Create(changes()),
            "TaskUpdate" => match text(input, "taskId", ID_BYTES) {
                Some(id) if input.text("status") == Some("deleted") => Call::Delete(id),
                Some(id) => Call::Update(id, changes()),
                None => return true,
            },
            "TaskList" => Call::List,
            "TaskGet" => return true,
            _ => return false,
        };
        if self.pending.len() < MAX_PENDING {
            self.pending.insert(id.to_owned(), call);
        }
        true
    }

    fn settle(&mut self, call: Call, output: &Value) -> Option<()> {
        match call {
            Call::Create(new) => {
                let task = &output["task"];
                let id = text(task, "id", ID_BYTES)?;
                if self.tasks.len() >= MAX_PLAN_ENTRIES || self.position(&id).is_some() {
                    return None;
                }
                self.tasks.push(Task {
                    id,
                    subject: text(task, "subject", LABEL_BYTES)
                        .or(new.subject)
                        .unwrap_or_default(),
                    active_form: new.active_form,
                    status: NormalizedPlanState::Pending,
                });
            }
            Call::Update(..) | Call::Delete(_) if output["success"] == false => return None,
            Call::Delete(id) => {
                let index = self.position(&id)?;
                self.tasks.remove(index);
            }
            Call::Update(id, new) => {
                let index = self.position(&id)?;
                let task = &mut self.tasks[index];
                task.subject = new.subject.unwrap_or_else(|| task.subject.clone());
                task.active_form = new.active_form.or_else(|| task.active_form.take());
                task.status = new.status.unwrap_or(task.status);
            }
            Call::List => {
                let listed = output.list("tasks")?.iter().take(MAX_PLAN_ENTRIES);
                let tasks = listed.filter_map(|entry| {
                    let id = text(entry, "id", ID_BYTES)?;
                    let known = self.position(&id).map(|index| &self.tasks[index]);
                    Some(Task {
                        subject: text(entry, "subject", LABEL_BYTES)?,
                        active_form: known.and_then(|task| task.active_form.clone()),
                        status: entry
                            .text("status")
                            .and_then(plan_state)
                            .unwrap_or(NormalizedPlanState::Pending),
                        id,
                    })
                });
                let tasks: Vec<_> = tasks.collect();
                if tasks == self.tasks {
                    return None;
                }
                self.tasks = tasks;
            }
        }
        Some(())
    }

    fn position(&self, id: &str) -> Option<usize> {
        self.tasks.iter().position(|task| task.id == id)
    }

    fn entries(&self) -> Vec<NormalizedPlanEntry> {
        self.tasks
            .iter()
            .filter_map(|task| plan_entry(&task.subject, task.active_form.as_deref(), task.status))
            .collect()
    }
}

impl SdkBridge {
    pub(super) fn task_call(&mut self, id: &str, name: &str, input: &Value) -> bool {
        self.task_plan.begin(id, name, input)
    }

    pub(super) fn task_result(
        &mut self,
        id: &str,
        failed: bool,
        output: &Value,
        inbound: &mut Inbound,
    ) -> bool {
        let Some(call) = self.task_plan.pending.remove(id) else {
            return false;
        };
        if !failed && self.task_plan.settle(call, output).is_some() {
            inbound.push(BridgeEvent::Plan(self.task_plan.entries()));
        }
        true
    }
}
