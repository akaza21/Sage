use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::SystemTime,
};

use sage_acp_core::{
    AdapterBatch, AdapterEvent, AdapterIdentity, HarnessAdapter, ResourceMapper,
    shell_command_may_mutate,
};
use sage_acp_protocol::{
    contract::SafeText,
    file_diff::{PairAdmission, admit_pair, line_change_counts},
    intent::{
        ExternalId, FileChangeFacts, FileChangeOperation, NormalizedPayload, SafeResourceLocation,
        SafeResourceRef, ToolCategory,
    },
    lifecycle::{ItemLifecycle, TurnState},
};
use sage_core::limits::LIMITS;
use tokio::{
    task::JoinHandle,
    time::{Instant, timeout_at},
};

use super::super::{AdapterPump, batch_journal::AdapterBatchJournal};
use crate::turn_workspace::{
    CAPTURE_DEADLINE, CommandFileChange, FileText, FolderBeforeCommand, ReportedEdit, remember,
};

const RUNNING_COMMANDS: usize = 64;
const RETRIES_IN_A_ROW: usize = 3;
const FILES_PER_TURN: usize = LIMITS.wire.items_per_turn as usize / 2;

type Compared = Vec<(FolderBeforeCommand, Vec<CommandFileChange>)>;

#[derive(Default)]
enum Trees {
    #[default]
    NotTaken,
    Working(JoinHandle<Compared>),
    Ready(Vec<FolderBeforeCommand>),
    Stopped,
}

#[derive(Default)]
pub(in crate::adapter_pump) struct CommandFiles {
    trees: Trees,
    running: Vec<(ExternalId, SystemTime)>,
    waiting: Option<(AdapterIdentity, SystemTime)>,
    comparing: Option<AdapterIdentity>,
    retries: usize,
    edits: HashMap<(PathBuf, String), FileText>,
    reported: usize,
}

impl CommandFiles {
    pub(in crate::adapter_pump) fn approved(&mut self) {
        if let [(_, started)] = self.running.as_mut_slice() {
            *started = SystemTime::now();
        }
    }

    fn note(&mut self, id: &AdapterIdentity, lifecycle: ItemLifecycle) {
        let known = self
            .running
            .iter()
            .position(|(key, _)| *key == id.external_id);
        if !lifecycle.is_terminal() {
            if known.is_none() && self.running.len() < RUNNING_COMMANDS {
                self.running
                    .push((id.external_id.clone(), SystemTime::now()));
            }
            return;
        }
        let mut started = known.map_or(SystemTime::UNIX_EPOCH, |_| SystemTime::now());
        for (_, other) in &self.running {
            started = started.min(*other);
        }
        if let Some(known) = known {
            self.running.swap_remove(known);
        }
        if let Some((_, waiting)) = &self.waiting {
            started = started.min(*waiting);
        }
        self.waiting = Some((id.clone(), started));
    }

    fn compare_waiting(&mut self, session: &str) {
        let Trees::Ready(_) = &self.trees else {
            return;
        };
        let Some((id, started)) = self.waiting.take() else {
            return;
        };
        if let Trees::Ready(trees) = std::mem::take(&mut self.trees) {
            let is_any_read = trees.iter().any(FolderBeforeCommand::is_read);
            self.retries = if is_any_read { 0 } else { self.retries + 1 };
            if self.retries > RETRIES_IN_A_ROW {
                self.trees = Trees::Stopped;
                return;
            }
            self.comparing = is_any_read.then_some(id);
            let session = session.to_owned();
            self.trees = Trees::Working(tokio::spawn(async move {
                let mut compared = Vec::new();
                for tree in trees {
                    if is_any_read && !tree.is_read() {
                        compared.push((tree, Vec::new()));
                    } else {
                        compared.extend(tree.changes_since(started, &session).await);
                    }
                }
                compared
            }));
        }
    }

    async fn compared(&mut self, deadline: Option<Instant>) -> Option<Compared> {
        let Trees::Working(task) = &mut self.trees else {
            return None;
        };
        if deadline.is_none() && !task.is_finished() {
            return None;
        }
        let until = deadline.unwrap_or_else(Instant::now);
        let mut compared = match timeout_at(until, &mut *task).await {
            Ok(done) => done.unwrap_or_default(),
            Err(_) => {
                task.abort();
                Vec::new()
            }
        };
        for ((root, path), text) in self.edits.drain() {
            for (tree, changes) in compared.iter_mut().filter(|(tree, _)| tree.root() == root) {
                changes.retain(|change| change.path != path || change.after != text);
                tree.note_reported_edit(path.clone(), text.clone());
            }
        }
        self.trees = Trees::Stopped;
        Some(compared)
    }
}

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(in crate::adapter_pump) async fn command_files(
        &mut self,
        events: &[AdapterEvent],
    ) -> Vec<AdapterBatch> {
        self.remember_reported_edits(events);
        let mut batches = Vec::new();
        if self.terminal.is_some() || matches!(self.command_files.trees, Trees::Stopped) {
            return batches;
        }
        if matches!(self.command_files.trees, Trees::NotTaken) {
            let roots = self.resources.lexical_roots();
            let roots: Vec<_> = roots.into_iter().map(Path::to_path_buf).collect();
            self.command_files.trees = Trees::Working(tokio::spawn(async move {
                let mut trees = Vec::new();
                for root in roots {
                    let tree = FolderBeforeCommand::take(root).await;
                    trees.extend(tree.map(|tree| (tree, Vec::new())));
                }
                trees
            }));
        }
        for resource in events.iter().filter_map(reported_edit) {
            let path = resource.relative_path.as_str();
            for root in self.resources.lexical_roots() {
                let text = FileText::read_now(root, path);
                match &mut self.command_files.trees {
                    Trees::Ready(trees) => trees
                        .iter_mut()
                        .filter(|tree| tree.root() == root)
                        .for_each(|tree| tree.note_reported_edit(path.to_owned(), text.clone())),
                    _ => {
                        let file = (root.to_path_buf(), path.to_owned());
                        self.command_files.edits.insert(file, text);
                    }
                }
            }
        }
        if self.command_files.edits.len() > RUNNING_COMMANDS {
            self.command_files.edits.clear();
            self.command_files.trees = Trees::Stopped;
            return batches;
        }
        for (id, lifecycle) in events.iter().filter_map(writing_command) {
            self.command_files.note(id, lifecycle);
        }
        let deadline = events
            .iter()
            .any(ends_turn)
            .then(|| Instant::now() + CAPTURE_DEADLINE * 2);
        loop {
            self.command_files
                .compare_waiting(self.intent.owner.session_id.as_str());
            let files = &self.command_files;
            let wait = deadline.filter(|_| {
                files.comparing.is_some() || files.waiting.is_some() && files.retries == 0
            });
            let Some(compared) = self.command_files.compared(wait).await else {
                return batches;
            };
            let command = self.command_files.comparing.take();
            let mut trees = Vec::new();
            for (tree, changes) in compared {
                let room = FILES_PER_TURN - self.command_files.reported;
                for change in changes.into_iter().take(room) {
                    let file = command
                        .as_ref()
                        .and_then(|command| self.command_file(tree.root(), command, change));
                    self.command_files.reported += usize::from(file.is_some());
                    batches.extend(file);
                }
                trees.push(tree);
            }
            if trees.is_empty() {
                return batches;
            }
            self.command_files.trees = Trees::Ready(trees);
        }
    }

    fn remember_reported_edits(&self, events: &[AdapterEvent]) {
        for event in events {
            let AdapterEvent::FilePair {
                external_item_id,
                old_text,
                new_text,
                ..
            } = event
            else {
                continue;
            };
            let mut items = events.iter().filter(|event| {
                matches!(event, AdapterEvent::Item { id, .. } if id.external_id == *external_item_id)
            });
            let Some(resource) = items.find_map(reported_edit) else {
                continue;
            };
            let path = resource.relative_path.as_str();
            for root in self.resources.lexical_roots() {
                if self.resources.resource_in_root(root, path).as_ref() != Some(resource) {
                    continue;
                }
                remember(ReportedEdit {
                    session: self.intent.owner.session_id.as_str().to_owned(),
                    root: root.to_path_buf(),
                    path: path.to_owned(),
                    old_text: old_text.clone(),
                    new_text: new_text.clone(),
                    at: SystemTime::now(),
                });
            }
        }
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
            .and_then(|(old, new)| {
                let [old, new] = [old, new].map(|text| text.replace("\r\n", "\n"));
                line_change_counts(&old, &new)
            })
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
        let payload = payload.found_by_command(true);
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

fn reported_edit(event: &AdapterEvent) -> Option<&SafeResourceRef> {
    let AdapterEvent::Item {
        lifecycle: ItemLifecycle::Completed,
        payload:
            NormalizedPayload::FileChangeDiff {
                resource: SafeResourceLocation::Resource { resource },
                by_command: false,
                ..
            },
        ..
    } = event
    else {
        return None;
    };
    Some(resource)
}

fn ends_turn(event: &AdapterEvent) -> bool {
    matches!(
        event,
        AdapterEvent::Turn {
            state: TurnState::Completed | TurnState::Failed,
            ..
        }
    )
}
