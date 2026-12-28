use sage_host_protocol::id::HostId;
use serde_json::{Value, json};

use super::body::text;
use crate::state::new_thread::HostNewThread;
use crate::state::selection_access::unsent_agent::UnsentAgent;
use crate::state::{ChatComposerSelection, NEW_THREAD_KEY, WorkbenchState};

impl WorkbenchState {
    pub(super) fn new_thread_target(&self, waiting_host: Option<HostId>) -> String {
        let waiting = waiting_host.and_then(|host_id| self.hosts.workspaces.get(&host_id));
        let Some(HostNewThread {
            chosen_project,
            own_agent,
            agents,
            ..
        }) = waiting.map(|workspace| &workspace.new_thread)
        else {
            let agent = self.unsent_agent(NEW_THREAD_KEY);
            let own_agent = self.new_thread.own_agent.as_ref();
            return write_target(self.new_thread_choice(), agent.as_ref(), own_agent);
        };
        let agent = agents.iter().find(|(key, _)| *key == NEW_THREAD_KEY);
        let agent = agent.map(|(_, agent)| agent);
        write_target(chosen_project.clone(), agent, own_agent.as_ref())
    }

    /// The computer a thread typed before the restart was meant for, while Sage shows another one
    /// and nothing else was chosen.
    pub(in crate::state) fn waiting_new_thread_host(&self) -> Option<HostId> {
        let host_id = self.async_refresh.unsent.new_thread_host?;
        let is_open = host_id == self.active_host_id();
        (!is_open && self.new_thread.chosen_project.is_none()).then_some(host_id)
    }

    pub(in crate::state) fn forget_new_thread_host(&mut self, host_id: HostId) {
        let waiting = &mut self.async_refresh.unsent.new_thread_host;
        waiting.take_if(|waiting| *waiting == host_id);
    }

    pub(super) fn unsent_agent_body(&self, chat_id: &str) -> Option<String> {
        let agent = self.unsent_agent(chat_id)?;
        self.is_unstarted_draft_chat(chat_id)
            .then(|| write_agent(&agent).to_string())
    }

    pub(super) fn read_unsent_agent(&mut self, chat_id: &str, body: &str) {
        let saved = serde_json::from_str(body).ok();
        if let Some(agent) = saved.and_then(|saved| read_agent(&saved)) {
            self.restore_unsent_agent(chat_id, agent);
        }
    }

    fn new_thread_choice(&self) -> Option<Option<String>> {
        let shown = || self.new_thread_project().map(|project| project.id.clone());
        let chosen = self.new_thread.chosen_project.clone();
        chosen.or_else(|| self.active_project.is_some().then(shown))
    }

    pub(in crate::state) fn keep_new_thread_project(&mut self) {
        if self.waiting_new_thread_host().is_some() {
            return;
        }
        if !self.typed_text(NEW_THREAD_KEY).trim().is_empty()
            || !self.attachments_for(NEW_THREAD_KEY).is_empty()
            || !self.context_chips_for(NEW_THREAD_KEY).is_empty()
        {
            self.new_thread.chosen_project = self.new_thread_choice();
        }
    }

    pub(super) fn restore_new_thread_target(&mut self, host_id: HostId, body: &str) {
        let Ok(saved) = serde_json::from_str::<Value>(body) else {
            return;
        };
        let is_active = host_id == self.active_host_id();
        let mut target = if is_active {
            self.take_new_thread()
        } else {
            std::mem::take(&mut self.hosts.workspaces.entry_mut(host_id).new_thread)
        };
        if let Some(project) = saved["project"].as_object() {
            target.chosen_project = Some(project.get("id").and_then(text));
        }
        if let Some(agent) = read_agent(&saved["agent"]) {
            target.agents.retain(|(key, _)| *key != NEW_THREAD_KEY);
            target.agents.push((NEW_THREAD_KEY, agent));
        }
        target.own_agent = read_agent(&saved["own_agent"]);
        if is_active {
            self.restore_new_thread(target);
        } else {
            self.hosts.workspaces.entry_mut(host_id).new_thread = target;
            self.async_refresh.unsent.new_thread_host = Some(host_id);
        }
    }
}

fn write_target(
    project: Option<Option<String>>,
    agent: Option<&UnsentAgent>,
    own_agent: Option<&UnsentAgent>,
) -> String {
    json!({
        "project": project.map(|id| json!({ "id": id })),
        "agent": agent.map(write_agent),
        "own_agent": own_agent.map(write_agent),
    })
    .to_string()
}

fn write_agent(agent: &UnsentAgent) -> Value {
    let chosen = &agent.selection;
    json!({
        "harness": chosen.harness_id,
        "model": chosen.model_id,
        "effort": chosen.effort,
        "access": chosen.access_mode,
        "access_unpicked": agent.is_access_unpicked,
    })
}

fn read_agent(saved: &Value) -> Option<UnsentAgent> {
    saved.is_object().then(|| UnsentAgent {
        selection: ChatComposerSelection {
            harness_id: text(&saved["harness"]),
            model_id: text(&saved["model"]),
            effort: text(&saved["effort"]),
            access_mode: serde_json::from_value(saved["access"].clone()).unwrap_or_default(),
            access_before_plan: None,
        },
        is_access_unpicked: saved["access_unpicked"] == true,
    })
}
