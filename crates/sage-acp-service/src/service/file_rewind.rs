use std::path::{Path, PathBuf};

use super::*;
use sage_acp_core::{ConfiguredResourceRoot, ContentState, NativeResourceMapper, NativeRpcReply};
use sage_acp_protocol::{
    contract::{SafeText, SageRootId, SageTurnId},
    intent::{RewindCapability, RewindTargets},
    scheduler::RuntimeOwner,
    session_control::{ConversationTarget, SessionControl},
};
use sage_acp_store::LastWrites;

mod view;

const PREVIEW_PATHS: usize = 200;
const NAME_BYTES: usize = 255;
const CHECK_HASH_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const RESTORED_NOT_CUT: &str =
    "Files were restored, but the conversation was not rewound.";
const RESTORED_UNCHECKED: &str = "Files were restored, but Sage could not check the result.";
pub(crate) const RESTORED_RECOVERING: &str =
    "Files were restored; this chat is recovering and the rewind did not finish.";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileRewindPreview {
    pub files: Vec<String>,
    pub file_count: u32,
    pub conflicts: Vec<String>,
    pub conflict_count: u32,
    pub unverified: Vec<String>,
    pub unverified_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    Unchanged,
    Changed,
    Unverified,
}

impl FileRewindPreview {
    fn add(&mut self, path: String, standing: Standing) {
        fn push(list: &mut Vec<String>, count: &mut u32, path: String) {
            if list.len() < PREVIEW_PATHS {
                list.push(path);
            }
            *count = count.saturating_add(1);
        }
        match standing {
            Standing::Unchanged => {}
            Standing::Changed => push(&mut self.conflicts, &mut self.conflict_count, path.clone()),
            Standing::Unverified => push(
                &mut self.unverified,
                &mut self.unverified_count,
                path.clone(),
            ),
        }
        push(&mut self.files, &mut self.file_count, path);
    }

    pub fn refusal(&self) -> Option<SessionControlError> {
        if self.conflict_count > 0 {
            return Some(refusal(&format!(
                "{} of the files changed since the agent wrote them. Rewind the conversation only.",
                self.conflict_count
            )));
        }
        (self.unverified_count > 0).then(|| {
            refusal(&format!(
                "Sage can't verify {} of the files in this chat. Rewind the conversation only.",
                self.unverified_count
            ))
        })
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

#[derive(Debug)]
pub(crate) enum FileRewindFailure<S> {
    Before(SessionControlError),
    Conflicts(FileRewindPreview),
    Staged {
        staged: S,
        restored: bool,
        error: SessionControlError,
    },
}

pub(crate) fn staged_error(restored: bool, error: SessionControlError) -> SessionControlError {
    match (restored, error) {
        (false, error) => error,
        (true, SessionControlError::Refused(_) | SessionControlError::Unavailable) => {
            refusal(RESTORED_NOT_CUT)
        }
        (true, _) => SessionControlError::RecoveryRequired(
            SafeText::new("controlSummary", RESTORED_RECOVERING).ok(),
        ),
    }
}

pub(crate) fn plan(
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

pub(crate) fn restore_then_cut<S>(
    target: &ConversationTarget,
    planned: &[PathBuf],
    preview: FileRewindPreview,
    control: Control<'_>,
    stage: impl FnOnce() -> Result<(S, SessionControl), SessionControlError>,
    remember: impl FnOnce(&[PathBuf]),
) -> Result<(S, Option<SafeText<512>>, bool), FileRewindFailure<S>> {
    if preview.refusal().is_some() {
        return Err(FileRewindFailure::Conflicts(preview));
    }
    let (staged, cut) = stage().map_err(FileRewindFailure::Before)?;
    let restored = !planned.is_empty();
    let summary = if restored {
        let restore = control(SessionControl::RewindFiles {
            target: target.clone(),
            dry_run: false,
        });
        let files = match restore {
            Ok(NativeRpcReply::FileRewindPlan(files)) => Some(files),
            Ok(NativeRpcReply::Controlled(_)) => plan(target, control).ok().map(|left| {
                let restored = planned.iter().filter(|file| !left.contains(file));
                restored.cloned().collect::<Vec<_>>()
            }),
            Ok(_) => {
                return Err(FileRewindFailure::Staged {
                    staged,
                    restored: false,
                    error: SessionControlError::RecoveryRequired(None),
                });
            }
            Err(error) => {
                return Err(FileRewindFailure::Staged {
                    staged,
                    restored: false,
                    error,
                });
            }
        };
        if let Some(files) = files {
            remember(&files);
            restored_summary(planned, &files)
        } else {
            SafeText::new("controlSummary", RESTORED_UNCHECKED).ok()
        }
    } else {
        SafeText::new("controlSummary", "No files needed restoring").ok()
    };
    match control(cut) {
        Ok(NativeRpcReply::Controlled(_)) => Ok((staged, summary, restored)),
        Ok(_) => Err(FileRewindFailure::Staged {
            staged,
            restored,
            error: SessionControlError::RecoveryRequired(None),
        }),
        Err(error) => Err(FileRewindFailure::Staged {
            staged,
            restored,
            error,
        }),
    }
}

fn restored_summary(planned: &[PathBuf], restored: &[PathBuf]) -> Option<SafeText<512>> {
    let unlisted = restored
        .iter()
        .filter(|file| !planned.contains(file))
        .count();
    let text = match (restored.len(), unlisted) {
        (count, 0) if count < planned.len() => {
            format!("Restored {count} of {} files", planned.len())
        }
        (1, 0) => "Restored 1 file".to_owned(),
        (count, 0) => format!("Restored {count} files"),
        (count, unlisted) => {
            format!("Restored {count} files, {unlisted} of them not in the preview")
        }
    };
    SafeText::new("controlSummary", text).ok()
}

pub(crate) fn refusal(text: &str) -> SessionControlError {
    SessionControlError::Refused(SafeText::new("controlSummary", text).ok())
}

pub(crate) struct Probed {
    shown: String,
    key: Option<(String, String)>,
    state: ContentState,
}

pub(crate) fn probe(mapper: &NativeResourceMapper, files: &[PathBuf]) -> Vec<Probed> {
    use sage_acp_core::ResourceMapper;
    let mut budget = CHECK_HASH_BYTES;
    files
        .iter()
        .map(|file| {
            let resource = file.to_str().and_then(|path| {
                mapper
                    .map_existing(path)
                    .ok()
                    .or_else(|| mapper.map_missing_display(path))
            });
            match resource {
                Some(resource) => Probed {
                    state: mapper
                        .probe(&resource)
                        .map_or(ContentState::Unreadable, |probe| probe.state(&mut budget)),
                    shown: resource.relative_path.as_str().to_owned(),
                    key: Some((
                        resource.root_id.as_str().to_owned(),
                        resource.relative_path.as_str().to_owned(),
                    )),
                },
                None => Probed {
                    shown: file_name(file),
                    key: None,
                    state: ContentState::Unreadable,
                },
            }
        })
        .collect()
}

pub(crate) fn compare(probed: Vec<Probed>, writes: &LastWrites) -> FileRewindPreview {
    let mut preview = FileRewindPreview::default();
    for file in probed {
        let recorded = file
            .key
            .as_ref()
            .and_then(|key| writes.get(key).copied().flatten());
        let standing = match (recorded, file.state) {
            (Some(recorded), ContentState::Present(current)) if recorded == current => {
                Standing::Unchanged
            }
            (Some(_), ContentState::Present(_) | ContentState::Missing) => Standing::Changed,
            _ => Standing::Unverified,
        };
        preview.add(file.shown, standing);
    }
    preview
}

fn file_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map_or_else(|| "(unnamed)".into(), |name| name.to_string_lossy());
    let mut end = name.len().min(NAME_BYTES);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].to_owned()
}

impl AcpService {
    fn project_mapper(&self, project: &str) -> Result<NativeResourceMapper, SessionControlError> {
        let roots =
            sage_workbench_store::ProjectRegistryStore::root_records(&self.database, project)
                .map_err(|_| SessionControlError::Unavailable)?;
        NativeResourceMapper::new(
            roots
                .into_iter()
                .map(|root| {
                    Ok(ConfiguredResourceRoot {
                        root_id: SageRootId::parse(&root.id)
                            .map_err(|_| SessionControlError::Unavailable)?,
                        canonical_native_root: root.absolute_path,
                    })
                })
                .collect::<Result<Vec<_>, SessionControlError>>()?,
        )
        .map_err(|_| SessionControlError::Unavailable)
    }

    pub(crate) async fn check_files(
        &self,
        owner: &RuntimeOwner,
        files: Vec<PathBuf>,
    ) -> Result<FileRewindPreview, SessionControlError> {
        let mapper = self.project_mapper(owner.project_id.as_str())?;
        let probed = sage_core::rt::spawn_blocking(move || probe(&mapper, &files))
            .await
            .map_err(|_| SessionControlError::Unavailable)?;
        let writes = sage_acp_store::last_writes(&self.database, owner.session_id.as_str())
            .map_err(|_| SessionControlError::RecoveryRequired(None))?;
        Ok(compare(probed, &writes))
    }

    fn remember_restored(
        &self,
        owner: &RuntimeOwner,
        undone: &SageTurnId,
        files: &[PathBuf],
    ) -> Result<(), SessionControlError> {
        let restored: Vec<_> = probe(&self.project_mapper(owner.project_id.as_str())?, files)
            .into_iter()
            .filter_map(|file| match (file.key, file.state) {
                (Some(key), ContentState::Present(digest)) => Some((key, digest)),
                _ => None,
            })
            .collect();
        sage_acp_store::record_restored_files(
            &self.database,
            owner.session_id.as_str(),
            undone.as_str(),
            &restored,
            sage_core::time::now_millis(),
        )
        .map_err(|_| SessionControlError::Unavailable)
    }

    pub(super) async fn rewind_files_then_cut(
        &self,
        owner: &RuntimeOwner,
        target: &ConversationTarget,
        control: Control<'_>,
        stage: impl FnOnce() -> Result<
            (sage_acp_store::TurnUndoneCommand, SessionControl),
            SessionControlError,
        >,
    ) -> Result<
        (
            sage_acp_store::TurnUndoneCommand,
            Option<SafeText<512>>,
            bool,
        ),
        SessionControlError,
    > {
        let planned = plan(target, control)?;
        let preview = self.check_files(owner, planned.clone()).await?;
        let remember = |files: &[PathBuf]| {
            if let Err(error) = self.remember_restored(owner, &target.turn_id, files) {
                tracing::warn!(?error, "restored files cannot be verified by the next undo");
            }
        };
        match restore_then_cut(target, &planned, preview, control, stage, remember) {
            Ok(done) => Ok(done),
            Err(FileRewindFailure::Before(error)) => Err(error),
            Err(FileRewindFailure::Conflicts(preview)) => Err(preview
                .refusal()
                .unwrap_or(SessionControlError::Unavailable)),
            Err(FileRewindFailure::Staged {
                staged,
                restored,
                error,
            }) => Err(staged_error(
                restored,
                self.abandon_staged(owner, &staged, error),
            )),
        }
    }

    pub async fn preview_file_rewind(
        &self,
        owner: &RuntimeOwner,
        before: &SageTurnId,
    ) -> Result<Option<FileRewindPreview>, SessionControlError> {
        if !offers_file_rewind(self.session_rewind(owner)?) {
            return Ok(None);
        }
        let target = self.rewind_target(owner, before)?;
        let files = plan(&target, &mut |control| {
            self.session_control_reply(owner.clone(), control)
        })?;
        self.check_files(owner, files).await.map(Some)
    }

    pub(super) fn session_rewind(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<RewindCapability, SessionControlError> {
        let json =
            sage_acp_store::session_capabilities_by_id(&self.database, owner.session_id.as_str())
                .map_err(|_| SessionControlError::RecoveryRequired(None))?
                .ok_or(SessionControlError::RecoveryRequired(None))?;
        serde_json::from_str::<sage_acp_protocol::intent::CapabilitySnapshotV1>(&json)
            .map(|capabilities| capabilities.rewind)
            .map_err(|_| SessionControlError::Unavailable)
    }

    pub(super) fn rewind_target(
        &self,
        owner: &RuntimeOwner,
        turn: &SageTurnId,
    ) -> Result<ConversationTarget, SessionControlError> {
        sage_acp_store::load_rewind_target(
            &self.database,
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            owner.session_id.as_str(),
            turn.as_str(),
        )
        .map_err(|error| match error {
            StoreError::RewindUnavailable { reason } => refusal(reason),
            _ => SessionControlError::Unavailable,
        })
    }
}
