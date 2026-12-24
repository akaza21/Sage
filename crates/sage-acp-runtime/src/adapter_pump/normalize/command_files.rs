use std::{path::Path, time::SystemTime};

use sage_acp_core::{
    AdapterBatch, AdapterEvent, AdapterIdentity, HarnessAdapter, ResourceMapper,
    shell_command_may_mutate,
};
use sage_acp_protocol::{
    contract::SafeText,
    file_diff::{PairAdmission, admit_pair, line_change_counts},
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        ToolCategory,
    },
    lifecycle::ItemLifecycle,
};
use sage_core::limits::LIMITS;
use tokio::task::JoinHandle;

use super::super::{AdapterPump, batch_journal::AdapterBatchJournal};
use crate::turn_workspace::{CommandFileChange, FileText, TreeBeforeCommand};

const RUNNING_COMMANDS: usize = 64;
const FILES_PER_TURN: usize = LIMITS.wire.items_per_turn as usize / 2;

#[derive(Default)]
enum Trees {
    #[default]
    NotTaken,
    Taking(JoinHandle<Vec<TreeBeforeCommand>>),
    Ready(Vec<TreeBeforeCommand>),
}

#[derive(Default)]
pub(in crate::adapter_pump) struct CommandFiles {
    trees: Trees,
    running: Vec<(ExternalId, SystemTime)>,
    reported: usize,
}

impl CommandFiles {
    pub(in crate::adapter_pump) fn approved(&mut self) {
        if let [(_, started)] = self.running.as_mut_slice() {
            *started = SystemTime::now();
        }
    }

    async fn take_trees(&mut self) -> Vec<TreeBeforeCommand> {
        match std::mem::take(&mut self.trees) {
            Trees::NotTaken => Vec::new(),
            Trees::Taking(trees) => trees.await.unwrap_or_default(),
            Trees::Ready(trees) => trees,
        }
    }
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(in crate::adapter_pump) async fn command_files(
        &mut self,
        events: &[AdapterEvent],
    ) -> Vec<AdapterBatch> {
        let mut batches = Vec::new();
        if self.terminal.is_some() {
            return batches;
        }
        if matches!(self.command_files.trees, Trees::NotTaken) {
            let roots: Vec<_> = self.resources.lexical_roots();
            let roots: Vec<_> = roots.into_iter().map(Path::to_path_buf).collect();
            self.command_files.trees = Trees::Taking(tokio::spawn(async move {
                let mut trees = Vec::new();
                for root in roots {
                    trees.extend(TreeBeforeCommand::take(root).await);
                }
                trees
            }));
        }
        let edits: Vec<_> = events.iter().filter_map(reported_edit).collect();
        if !edits.is_empty() {
            let mut trees = self.command_files.take_trees().await;
            for tree in &mut trees {
                edits.iter().for_each(|path| tree.note_reported_edit(path));
            }
            self.command_files.trees = Trees::Ready(trees);
        }
        for event in events {
            let Some((id, lifecycle)) = writing_command(event) else {
                continue;
            };
            let running = &mut self.command_files.running;
            let known = running.iter().position(|(key, _)| *key == id.external_id);
            if !lifecycle.is_terminal() {
                if known.is_none() && running.len() < RUNNING_COMMANDS {
                    running.push((id.external_id.clone(), SystemTime::now()));
                    let trees = self.command_files.take_trees().await;
                    self.command_files.trees = Trees::Ready(trees);
                }
                continue;
            }
            let started = running.iter().map(|(_, started)| *started).min();
            if let Some(known) = known {
                running.swap_remove(known);
            }
            let mut next = Vec::new();
            let mut all_known = true;
            for tree in self.command_files.take_trees().await {
                let Some((tree, changes)) = tree.changes_since(started).await else {
                    all_known = false;
                    continue;
                };
                let room = FILES_PER_TURN - self.command_files.reported;
                let known = batches.len();
                batches.extend(
                    changes
                        .into_iter()
                        .take(room)
                        .filter_map(|change| self.command_file(&tree.root, id, change)),
                );
                self.command_files.reported += batches.len() - known;
                next.push(tree);
            }
            if all_known {
                self.command_files.trees = Trees::Ready(next);
            }
        }
        batches
    }

    fn command_file(
        &mut self,
        root: &Path,
        command: &AdapterIdentity,
        change: CommandFileChange,
    ) -> Option<AdapterBatch> {
        let resource = SafeResourceLocation::Resource {
            resource: self.resources.resource_in_root(root, &change.path)?,
        };
        let operation = match (&change.before, &change.after) {
            (_, FileText::Missing) => FileChangeOperation::Deleted,
            (FileText::Missing, _) => FileChangeOperation::Created,
            _ => FileChangeOperation::Updated,
        };
        let texts = change.before.as_str().zip(change.after.as_str());
        let (additions, deletions) = texts
            .and_then(|(old, new)| line_change_counts(old, new))
            .unzip();
        let facts = FileChangeFacts {
            summary: SafeText::new("fileSummary", operation.describe(&resource)).ok()?,
            resource,
            additions,
            deletions,
            operation,
        };
        let id = AdapterIdentity {
            external_id: self.synthetic_item_id().ok()?,
            ..command.clone()
        };
        let admitted = texts.map(|(old, new)| (old, new, admit_pair(old, new)));
        let (payload, pair) = match admitted {
            Some((
                old,
                new,
                PairAdmission::Admitted {
                    old_bytes,
                    new_bytes,
                    digest,
                },
            )) => (
                NormalizedPayload::file_admitted(
                    facts,
                    0,
                    (old_bytes as u64, new_bytes as u64),
                    digest,
                ),
                Some(AdapterEvent::FilePair {
                    id: id.clone(),
                    external_item_id: id.external_id.clone(),
                    old_text: old.to_owned(),
                    new_text: new.to_owned(),
                }),
            ),
            _ => (NormalizedPayload::file_summary_only(facts, true), None),
        };
        let item = AdapterEvent::Item {
            id,
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            payload,
        };
        AdapterBatch::new([item].into_iter().chain(pair).collect(), Vec::new()).ok()
    }
}

fn writing_command(event: &AdapterEvent) -> Option<(&AdapterIdentity, ItemLifecycle)> {
    let AdapterEvent::Item {
        id,
        lifecycle,
        payload:
            NormalizedPayload::ToolCall {
                category: ToolCategory::Execute,
                label,
                input_summary,
                ..
            },
        ..
    } = event
    else {
        return None;
    };
    let command = input_summary
        .as_ref()
        .map_or(label.as_str(), |command| command.as_str());
    shell_command_may_mutate(command).then_some((id, *lifecycle))
}

fn reported_edit(event: &AdapterEvent) -> Option<&str> {
    let AdapterEvent::Item {
        lifecycle: ItemLifecycle::Completed,
        payload:
            NormalizedPayload::FileChangeDiff {
                resource: SafeResourceLocation::Resource { resource },
                ..
            },
        ..
    } = event
    else {
        return None;
    };
    Some(resource.relative_path.as_str())
}
