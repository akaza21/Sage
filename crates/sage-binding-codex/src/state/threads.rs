use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::NormalizedPayload,
};

use super::{CodexAdapter, push_bounded};

const CHILD_THREADS_MAX: usize = 32;
const SUBAGENT_LABELS_MAX: usize = 300;

impl CodexAdapter {
    pub(crate) fn enrich_subagent_payload(&mut self, payload: &mut NormalizedPayload) {
        let NormalizedPayload::Collaboration {
            label,
            agent_key,
            agent_keys,
            receiver_labels,
            ..
        } = payload
        else {
            return;
        };
        let labels = &mut self.subagent_labels;
        if let Some(key) = agent_key {
            let known = labels.iter_mut().find(|(agent, _)| agent == key);
            match known {
                Some((_, known)) if label.as_str() == "Subagent" => *label = known.clone(),
                Some((_, known)) => *known = label.clone(),
                None if label.as_str() == "Subagent" => {}
                None => push_bounded(labels, SUBAGENT_LABELS_MAX, (key.clone(), label.clone())),
            }
        }
        if agent_keys.as_slice().is_empty() {
            return;
        }
        let receivers = agent_keys.as_slice().iter().map(|key| {
            let known = labels.iter().find(|(agent, _)| agent == key);
            SafeText::new(
                "receiverLabel",
                known.map_or("", |(_, label)| label.as_str()),
            )
        });
        if let Ok(receivers) = receivers.collect()
            && let Ok(bounded) = BoundedVec::new("receiverLabels", receivers)
        {
            *receiver_labels = bounded;
        }
    }

    pub(crate) fn learn_bound_child(&mut self, child: &str) {
        if !(self.bound_child_threads.iter()).any(|known| known.as_str() == child)
            && let Ok(child) = SafeText::new("childThreadId", child)
        {
            push_bounded(&mut self.bound_child_threads, CHILD_THREADS_MAX, child);
        }
    }

    pub(crate) fn is_bound_child_thread(&self, thread: &str) -> bool {
        self.goal_supported()
            && (self.bound_child_threads.iter()).any(|known| known.as_str() == thread)
    }

    pub(crate) fn learn_child_threads(&mut self, payload: &NormalizedPayload) {
        let NormalizedPayload::Collaboration {
            operation: Some(operation),
            agent_key,
            agent_keys,
            ..
        } = payload
        else {
            return;
        };
        let keys = match operation.as_str() {
            "spawnAgent" => agent_keys.as_slice(),
            "started" | "interacted" | "interrupted" => agent_key.as_slice(),
            _ => &[],
        };
        for key in keys {
            if self.bound_thread_id() != Some(key.as_str()) && !self.is_child_thread(key.as_str()) {
                push_bounded(&mut self.child_threads, CHILD_THREADS_MAX, key.clone());
            }
        }
    }

    pub(crate) fn is_child_thread(&self, thread: &str) -> bool {
        (self.child_threads.iter()).any(|known| known.as_str() == thread)
    }

    pub(crate) fn ignore_unbound_thread_notification(&mut self, thread: &str) -> bool {
        if self.bound_thread_id() == Some(thread) {
            return false;
        }
        if self.is_child_thread(thread)
            || self.is_fork_thread(thread)
            || self.is_bound_child_thread(thread)
        {
            return true;
        }
        if self.child_threads.is_empty() {
            return false;
        }
        if !std::mem::replace(&mut self.unknown_child_notification_reported, true)
            && crate::incoming::reports_diagnostics()
        {
            tracing::warn!("Codex unbound-thread notification ignored after subagent activity");
        }
        true
    }
}
