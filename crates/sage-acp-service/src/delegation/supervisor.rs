use sage_core::blocking::in_place;
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

use sage_workbench_store::{
    ReconcileReport, RedispatchChild, is_delegated_child_or_parent, list_non_settled_subthreads,
    list_queued_redispatch, reconcile_delegation_on_startup,
};

use super::supervisor_handle::DelegationSupervisor;
use super::supervisor_ops::stored_access;
use super::wake::WAKE_BATCH_WINDOW;

impl DelegationSupervisor {
    pub async fn run(mut self) {
        while !self.stopped {
            in_place(|| self.resync_if_asked());
            let wakes = self.pending_wakes.values().copied();
            let next = wakes.chain(self.watchdog.next_deadline()).min();
            let left = next.map(|when| when.saturating_duration_since(self.handle.now()));
            tokio::select! {
                command = self.rx.recv() => {
                    let Some(command) = command else { break };
                    in_place(|| command(&mut self));
                }
                () = tokio::time::sleep(left.unwrap_or(Duration::MAX)), if left.is_some() => {
                    in_place(|| self.process_deadlines());
                }
            }
        }
        self.handle.shared.changed.send_replace(true);
    }

    pub(super) fn resync_if_asked(&mut self) {
        if self.handle.shared.resync.swap(false, Ordering::AcqRel) {
            self.resync_non_settled();
        }
    }

    pub(super) fn reconcile_on_startup(
        &mut self,
        missing_bindings: &HashSet<String>,
    ) -> ReconcileReport {
        let report = reconcile_delegation_on_startup(&self.handle.database, |binding| {
            missing_bindings.contains(binding)
        })
        .unwrap_or_default();
        self.redispatch(&report.redispatch_queued);
        report
    }

    fn redispatch(&mut self, children: &[RedispatchChild]) {
        for child in children {
            self.dispatch_queued(
                &child.project_id,
                &child.child_chat_id,
                child.initial_prompt.clone(),
                stored_access(&child.access_mode),
            );
        }
    }

    pub(super) fn resync_non_settled(&mut self) {
        self.redispatch(&list_queued_redispatch(&self.handle.database, 64).unwrap_or_default());
        let open = list_non_settled_subthreads(&self.handle.database, 64);
        for (project, child) in open.unwrap_or_default() {
            self.on_turn_notice(&project, &child);
        }
    }

    pub(super) fn on_turn_notice(&mut self, project: &str, chat: &str) {
        let Ok((is_child, is_parent)) =
            is_delegated_child_or_parent(&self.handle.database, project, chat)
        else {
            return;
        };
        if is_child {
            self.reconcile_child(project, chat);
        }
        if is_parent {
            self.handle.on_parent_turn(project, chat);
        }
    }

    pub(super) fn schedule_parent_wake(&mut self, project: &str, parent: &str) {
        let when = self.handle.now() + WAKE_BATCH_WINDOW;
        self.pending_wakes
            .entry((project.to_owned(), parent.to_owned()))
            .or_insert(when);
    }

    pub(super) fn process_deadlines(&mut self) {
        let now = self.handle.now();
        let mut due: Vec<_> = self
            .pending_wakes
            .extract_if(|_, when| *when <= now)
            .collect();
        due.sort_by_key(|(_, when)| *when);
        for ((project, parent), _) in due {
            self.handle.deliver_parent_wake(&project, &parent);
        }
        self.poll_watchdog(now);
    }
}
