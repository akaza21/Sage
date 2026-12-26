//! FIFO durable prompt queue drain and cleanup for delegated child chats (`Q2`).

use std::collections::HashSet;

use sage_workbench_store::{
    DelegatedSubthreadSummary, SubthreadState, SubthreadTransition,
    reconcile_missing_delegation_parent_bindings,
};

use super::runner::ChildTurnRequest;
use super::supervisor_handle::DelegationSupervisor;
use super::supervisor_ops::child_turn;
use crate::chat_queue::ChatQueueStore as _;

#[derive(PartialEq, Eq)]
pub(super) enum FollowUp {
    None,
    Started,
    Failed,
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
        for (project, _, child) in &orphaned {
            self.stop_child(project, child);
        }
        let parents: HashSet<_> = orphaned.iter().map(|(p, parent, _)| (p, parent)).collect();
        for (project, parent) in parents {
            self.handle.tell_parent(project, parent);
        }
        orphaned.into_iter().map(|(_, _, child)| child).collect()
    }

    /// Pops the next queued follow-up prompt (FIFO) when a child finishes a turn and dispatches it.
    /// Claims `Completed -> Starting` before popping so a lost claim never discards a prompt, and
    /// clears remaining queued prompts on failure so archiving the child chat is never blocked (`Q4`).
    pub(super) fn start_follow_up(&mut self, child: &DelegatedSubthreadSummary) -> FollowUp {
        let (project, child_id) = (&child.project_id, &child.child_chat_id);
        let handle = &self.handle;
        let has_queued = handle
            .database
            .project_chat_queued_prompts(project)
            .is_ok_and(|queued| queued.get(child_id).is_some_and(|own| !own.is_empty()));
        if !has_queued {
            return FollowUp::None;
        }
        let Some(runner) = handle.runner() else {
            handle.fail_child(project, child_id, SubthreadState::Completed);
            return FollowUp::Failed;
        };
        if !handle.claim_child(project, child_id, SubthreadState::Completed) {
            return FollowUp::None;
        }
        let popped = handle
            .database
            .pop_next_chat_queued_prompt(project, child_id);
        let Ok(Some(queued)) = popped else {
            let unclaimed =
                SubthreadTransition::new(&[SubthreadState::Starting], SubthreadState::Completed);
            handle.move_child(project, child_id, unclaimed);
            return FollowUp::None;
        };
        let request = ChildTurnRequest {
            binding_id: Some(queued.binding_id),
            model_id: queued.model_id,
            ..child_turn(child, queued.text, queued.id)
        };
        if runner.start_turn(request).is_err() {
            handle.fail_child(project, child_id, SubthreadState::Starting);
            return FollowUp::Failed;
        }
        self.track_running(project, child_id, false);
        FollowUp::Started
    }
}
