use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use super::{session_control::controlled, stored_session::keys, *};
use sage_acp_core::{ConfiguredResourceRoot, ContentState, NativeResourceMapper, NativeRpcReply};
use sage_acp_protocol::{
    contract::{SafeText, SageRootId, SageTurnId},
    intent::{RewindCapability, RewindTargets},
    scheduler::RuntimeOwner,
    session_control::{ConversationTarget, SessionControl},
};
use sage_acp_store::{AgentWrites, BetweenTurns, FileKey, TurnUndoneCommand};
use sage_core::text::clip_utf8;
use sage_project::RootRecord;
use sage_workbench_store::ProjectRegistryStore;

const NAME_BYTES: usize = 255;
const CHECK_HASH_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const RESTORED_NOT_CUT: &str =
    "Files were restored, but the conversation was not rewound.";
const RESTORED_UNCHECKED: &str = "Files were restored, but Sage could not check the result.";
pub(crate) const RESTORED_RECOVERING: &str =
    "Files were restored; this chat is recovering and the rewind did not finish.";

#[derive(Debug, Default)]
struct NamedFiles {
    first: Option<String>,
    count: u32,
}

impl NamedFiles {
    fn add(&mut self, path: String) {
        self.first.get_or_insert(path);
        self.count = self.count.saturating_add(1);
    }

    fn refuse(&self, sentence: impl FnOnce(String) -> String) -> Result<(), SessionControlError> {
        let Some(first) = &self.first else {
            return Ok(());
        };
        let first = match first.len() {
            ..=NAME_BYTES => first.clone(),
            _ => file_name(Path::new(first)),
        };
        let named = match self.count {
            1 => format!("“{first}”"),
            count => format!("“{first}” and {} more", count - 1),
        };
        Err(refusal(&format!(
            "{} Rewind the conversation only.",
            sentence(named)
        )))
    }
}

pub(crate) fn offers_file_rewind(rewind: RewindCapability) -> bool {
    rewind.effects.conversation
        && rewind.effects.files
        && rewind.effects.file_preview
        && rewind.targets != RewindTargets::LatestTurn
}

pub(crate) type Control<'a> =
    &'a mut (dyn FnMut(SessionControl) -> Result<NativeRpcReply, SessionControlError> + Send);

pub(super) type StagedRewind = (TurnUndoneCommand, Option<SafeText<512>>, bool);

pub(crate) fn staged_error(restored: bool, error: SessionControlError) -> SessionControlError {
    match (restored, error) {
        (false, error) => error,
        (true, SessionControlError::Refused(_) | SessionControlError::Unavailable) => {
            refusal(RESTORED_NOT_CUT)
        }
        (true, _) => SessionControlError::RecoveryRequired(summary(RESTORED_RECOVERING)),
    }
}

fn plan(
    target: &ConversationTarget,
    control: Control<'_>,
) -> Result<Vec<PathBuf>, SessionControlError> {
    match control(SessionControl::RewindFiles {
        target: target.clone(),
        dry_run: true,
    })? {
        NativeRpcReply::FileRewindPlan(files) => Ok(files),
        NativeRpcReply::TooLarge => Err(refusal("Too many files changed to check them all.")),
        _ => Err(SessionControlError::RecoveryRequired(None)),
    }
}

fn restore(
    target: &ConversationTarget,
    planned: &[PathBuf],
    control: Control<'_>,
) -> Result<Option<SafeText<512>>, SessionControlError> {
    if planned.is_empty() {
        return Ok(summary("No files needed restoring"));
    }
    match control(SessionControl::RewindFiles {
        target: target.clone(),
        dry_run: false,
    })? {
        NativeRpcReply::FileRewindPlan(files) => Ok(restored_summary(planned, &files)),
        NativeRpcReply::Controlled(_) => Ok(plan(target, control).map_or_else(
            |_| summary(RESTORED_UNCHECKED),
            |left| rechecked_summary(planned, &left),
        )),
        _ => Err(SessionControlError::RecoveryRequired(None)),
    }
}

fn rechecked_summary(planned: &[PathBuf], left: &[PathBuf]) -> Option<SafeText<512>> {
    let count = planned.iter().filter(|file| !left.contains(file)).count();
    if count == planned.len() {
        return restored_summary(planned, planned);
    }
    summary(&format!("Restored {count} of {} files", planned.len()))
}

fn restored_summary(planned: &[PathBuf], restored: &[PathBuf]) -> Option<SafeText<512>> {
    let unlisted = restored
        .iter()
        .filter(|file| !planned.contains(file))
        .count();
    summary(&match (restored.len(), unlisted) {
        (1, 0) => "Restored 1 file".to_owned(),
        (count, 0) => format!("Restored {count} files"),
        (count, unlisted) => {
            format!("Restored {count} files, {unlisted} of them not in the preview")
        }
    })
}

pub(crate) fn summary(text: &str) -> Option<SafeText<512>> {
    SafeText::new("controlSummary", text).ok()
}

pub(crate) fn refusal(text: &str) -> SessionControlError {
    SessionControlError::Refused(summary(text))
}

struct Probed {
    shown: String,
    key: Option<FileKey>,
    state: ContentState,
}

fn probe(mapper: &NativeResourceMapper, files: &[PathBuf]) -> Vec<Probed> {
    use sage_acp_core::ResourceMapper;
    let mut budget = CHECK_HASH_BYTES;
    let resource = |file: &PathBuf| {
        let path = file.to_str()?;
        let mapped = mapper.map_existing(path).ok();
        mapped.or_else(|| mapper.map_missing_display(path))
    };
    files
        .iter()
        .map(|file| match resource(file) {
            Some(resource) => {
                let path = resource.relative_path.as_str().to_owned();
                Probed {
                    state: mapper
                        .probe(&resource)
                        .map_or(ContentState::Unreadable, |probe| probe.state(&mut budget)),
                    shown: path.clone(),
                    key: Some((resource.root_id.as_str().to_owned(), path)),
                }
            }
            None => Probed {
                shown: file_name(file),
                key: None,
                state: ContentState::Unreadable,
            },
        })
        .collect()
}

fn refuse_changed(
    probed: Vec<Probed>,
    writes: &HashMap<FileKey, AgentWrites>,
) -> Result<(), SessionControlError> {
    let (mut changed, mut unverified) = (NamedFiles::default(), NamedFiles::default());
    for Probed { shown, key, state } in probed {
        let writes = key
            .and_then(|key| writes.get(&key))
            .filter(|writes| !writes.expected.is_empty());
        let between_turns = match (writes, state) {
            (None, _) | (_, ContentState::Unreadable) => BetweenTurns::Unknown,
            (Some(writes), ContentState::Present(current))
                if writes.expected.contains(&current) =>
            {
                writes.between_turns
            }
            (Some(_), ContentState::Present(_) | ContentState::Missing) => BetweenTurns::Changed,
        };
        match between_turns {
            BetweenTurns::Untouched => {}
            BetweenTurns::Changed => changed.add(shown),
            BetweenTurns::Unknown => unverified.add(shown),
        }
    }
    changed.refuse(|files| format!("{files} changed since the agent's last edit."))?;
    unverified.refuse(|files| format!("Sage can't verify {files}."))
}

fn file_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map_or_else(|| "(unnamed)".into(), |name| name.to_string_lossy());
    clip_utf8(&name, NAME_BYTES).to_owned()
}

fn mapped(roots: Vec<RootRecord>) -> Option<NativeResourceMapper> {
    let roots = roots.into_iter().map(|root| {
        Some(ConfiguredResourceRoot {
            root_id: SageRootId::parse(&root.id).ok()?,
            canonical_native_root: root.absolute_path,
        })
    });
    NativeResourceMapper::new(roots.collect::<Option<Vec<_>>>()?).ok()
}

impl AcpService {
    async fn check_files(
        &self,
        owner: &RuntimeOwner,
        undone: &SageTurnId,
        files: Vec<PathBuf>,
    ) -> Result<(), SessionControlError> {
        let roots = ProjectRegistryStore::root_records(&self.database, owner.project_id.as_str());
        let mapper = roots
            .ok()
            .and_then(mapped)
            .ok_or(SessionControlError::Unavailable)?;
        let probed = sage_core::rt::spawn_blocking(move || probe(&mapper, &files))
            .await
            .map_err(|_| SessionControlError::Unavailable)?;
        let writes = sage_acp_store::agent_writes(
            &self.database,
            owner.session_id.as_str(),
            undone.as_str(),
            &probed.iter().filter_map(|file| file.key.clone()).collect(),
        )
        .map_err(|_| SessionControlError::RecoveryRequired(None))?;
        refuse_changed(probed, &writes)
    }

    pub(super) async fn rewind_files_then_cut(
        &self,
        owner: &RuntimeOwner,
        target: ConversationTarget,
        control: Control<'_>,
        stage: impl FnOnce() -> Result<TurnUndoneCommand, SessionControlError>,
    ) -> Result<StagedRewind, SessionControlError> {
        let planned = plan(&target, control)?;
        self.check_files(owner, &target.turn_id, planned.clone())
            .await?;
        let command = stage()?;
        let summary = restore(&target, &planned, control)
            .map_err(|error| self.abandon_staged(owner, &command, error))?;
        let restored = !planned.is_empty();
        match controlled(control(SessionControl::RewindConversation {
            before: target,
        })) {
            Ok(_) => Ok((command, summary, restored)),
            Err(error) => Err(staged_error(
                restored,
                self.abandon_staged(owner, &command, error),
            )),
        }
    }

    pub(super) fn session_rewind(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<RewindCapability, SessionControlError> {
        match self.stored_capabilities(owner) {
            Ok(Some(capabilities)) => Ok(capabilities.rewind),
            Err(StoreError::Corrupt("session capabilities")) => {
                Err(SessionControlError::Unavailable)
            }
            _ => Err(SessionControlError::RecoveryRequired(None)),
        }
    }

    pub(super) fn load_rewind_target(
        &self,
        owner: &RuntimeOwner,
        turn: &SageTurnId,
    ) -> Result<ConversationTarget, StoreError> {
        let (project, chat, session) = keys(owner);
        sage_acp_store::load_rewind_target(&self.database, project, chat, session, turn.as_str())
    }

    pub(super) fn rewind_target(
        &self,
        owner: &RuntimeOwner,
        turn: &SageTurnId,
    ) -> Result<ConversationTarget, SessionControlError> {
        self.load_rewind_target(owner, turn)
            .map_err(|error| match error {
                StoreError::RewindUnavailable { reason } => refusal(reason),
                _ => SessionControlError::Unavailable,
            })
    }
}
