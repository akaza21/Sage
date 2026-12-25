//! FIFO durable prompt queue drain and cleanup for delegated child chats (`Q2`).

use std::collections::HashSet;

use sage_workbench_store::{
    DelegatedSubthreadSummary, SubthreadState, SubthreadTransition,
    reconcile_missing_delegation_parent_bindings,
};

use crate::chat_queue::ChatQueueStore as _;

use super::runner::ChildTurnRequest;
use super::supervisor_handle::{DelegationHandle, DelegationSupervisor};
use super::supervisor_ops::child_turn;

#[derive(PartialEq, Eq)]
pub(super) enum FollowUp {
    None,
    Started,
    Failed,
}

impl DelegationHandle {
    /// Clears any pending durable follow-up prompts on a cancelled/failed child so archive is never blocked.
    pub(super) fn clear_queued_prompts(&self, project_id: &str, child_chat_id: &str) {
        let _ = self
            .database
            .replace_chat_queued_prompts(project_id, child_chat_id, &[]);
    }
}

impl DelegationSupervisor {
    /// Runs the orphan-only missing-parent-binding reconcile, cancelling any active runner turn,
    /// clearing durable follow-ups, untracking watchdogs, and notifying affected parents (`RC1`/`RC2`).
    pub(super) fn reconcile_missing_bindings(
        &mut self,
        missing_bindings: &HashSet<String>,
    ) -> Vec<String> {
        let orphaned =
            reconcile_missing_delegation_parent_bindings(&self.handle.database, |binding| {
                missing_bindings.contains(binding)
            })
            .unwrap_or_default();
        let mut parents = HashSet::new();
        let mut child_ids = Vec::with_capacity(orphaned.len());
        for (project_id, parent_chat_id, child_id) in orphaned {
            self.stop_child(&project_id, &child_id);
            parents.insert((project_id, parent_chat_id));
            child_ids.push(child_id);
        }
        for (project_id, parent_chat_id) in &parents {
            self.handle.tell_parent(project_id, parent_chat_id);
        }
        child_ids
    }

    /// Pops the next queued follow-up prompt (FIFO) when a child finishes a turn and dispatches it.
    /// Claims `Completed -> Starting` before popping so a lost claim never discards a prompt, and
    /// clears remaining queued prompts on failure so archiving the child chat is never blocked (`Q4`).
    pub(super) fn start_follow_up(
        &mut self,
        project_id: &str,
        child: &DelegatedSubthreadSummary,
    ) -> FollowUp {
        let child_chat_id = &child.child_chat_id;
        let handle = &self.handle;
        let has_queued = handle
            .database
            .project_chat_queued_prompts(project_id)
            .is_ok_and(|queued| queued.get(child_chat_id).is_some_and(|own| !own.is_empty()));
        if !has_queued {
            return FollowUp::None;
        }
        let Some(runner) = handle.runner() else {
            handle.fail_child(project_id, child_chat_id, SubthreadState::Completed);
            return FollowUp::Failed;
        };
        if !handle.claim_child(project_id, child_chat_id, SubthreadState::Completed) {
            return FollowUp::None;
        }
        let Ok(Some(queued)) = handle
            .database
            .pop_next_chat_queued_prompt(project_id, child_chat_id)
        else {
            let unclaimed =
                SubthreadTransition::new(&[SubthreadState::Starting], SubthreadState::Completed);
            handle.move_child(project_id, child_chat_id, unclaimed);
            return FollowUp::None;
        };
        let request = ChildTurnRequest {
            binding_id: Some(queued.binding_id),
            model_id: queued.model_id,
            ..child_turn(project_id, child, queued.text, queued.id)
        };
        if runner.start_turn(request).is_err() {
            handle.fail_child(project_id, child_chat_id, SubthreadState::Starting);
            return FollowUp::Failed;
        }
        self.track_started(project_id, child_chat_id);
        FollowUp::Started
    }
}
