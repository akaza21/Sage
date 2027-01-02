use std::{
    path::PathBuf,
    sync::{Arc, atomic::AtomicBool},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use sage_acp_core::{NativeRead, NativeRpcReply, NativeSessionsPage, hex};
use sage_acp_protocol::{
    codex_protocol::{ChildTurn, MAX_SNAPSHOT_BYTES},
    contract::{RequiredText, RuntimeEpoch, SageAgentSessionId, SageProjectId},
    intent::{CapabilitySnapshotV1, RewindCapability, RewindTargets},
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::RuntimeHost;
use sage_acp_store::{MaterializedImportOutcome, held_threads, import_lister, imported_threads};
use sage_binding_acp::import_runner::{
    AntigravityDiscoveredSession, AntigravityImportError, AntigravityLoadedSession,
    load_antigravity_sessions, scan_antigravity_sessions,
};
use sage_core::{
    error::{AppError, AppResult},
    time::now_millis,
};
use sage_workbench_store::{ChatReadMark, ImportChatStore as _, SettingsStore};

use super::{
    AcpService,
    import_parsers::{
        DiscoveredExternalSession, ImportParserError, ParsedImportedItem, ParsedImportedSession,
        ParsedImportedTurn,
    },
    native_read::NativeReadError,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedHistory {
    pub turns: Vec<ChildTurn>,
    pub retention_limited: bool,
}

impl ImportedHistory {
    fn encode_within_bounds(mut self) -> Option<String> {
        let sizes: Vec<usize> = self
            .turns
            .iter()
            .map(|turn| serde_json::to_vec(turn).map_or(usize::MAX, |bytes| bytes.len() + 1))
            .collect();
        let mut total = sizes
            .iter()
            .fold(64usize, |sum, size| sum.saturating_add(*size));
        let dropped = sizes
            .iter()
            .take_while(|size| {
                let over = total > MAX_SNAPSHOT_BYTES;
                total = total.saturating_sub(**size);
                over
            })
            .count();
        if dropped > 0 {
            self.turns.drain(..dropped);
            self.retention_limited = true;
        }
        serde_json::to_string(&self)
            .ok()
            .filter(|json| json.len() <= MAX_SNAPSHOT_BYTES)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportLister {
    pub session_id: SageAgentSessionId,
    pub runtime_epoch: RuntimeEpoch,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedSessions {
    #[serde(flatten)]
    pub page: NativeSessionsPage,
    pub lister: ImportLister,
}

impl AcpService {
    fn import_runtime(
        &self,
        project: &SageProjectId,
        pinned: Option<&ImportLister>,
    ) -> Result<(RuntimeOwner, Arc<RuntimeHost>), NativeReadError> {
        let pinned = pinned.map(|lister| (&lister.session_id, lister.runtime_epoch));
        let owner = import_lister(&self.database, project, pinned)
            .map_err(|_| NativeReadError::RecoveryRequired)?
            .ok_or(NativeReadError::Unavailable)?;
        let host = self
            .host_for(&owner)
            .map_err(|_| NativeReadError::Unavailable)?;
        Ok((owner, host))
    }

    pub fn list_importable_sessions(
        &self,
        project: &SageProjectId,
        cursor: Option<String>,
        lister: Option<&ImportLister>,
    ) -> Result<ListedSessions, NativeReadError> {
        let (owner, host) = self.import_runtime(project, lister)?;
        let excluded = imported_threads(&self.database, project)
            .map_err(|_| NativeReadError::RecoveryRequired)?;
        let read = NativeRead::ImportableSessions { cursor, excluded };
        match self.native_page(&owner, &host, read)? {
            NativeRpcReply::SessionsPage(mut page) => {
                let listed: Vec<_> = page
                    .sessions
                    .iter()
                    .map(|session| session.thread_id.as_str())
                    .collect();
                let held = held_threads(&self.database, project, &listed)
                    .map_err(|_| NativeReadError::RecoveryRequired)?;
                page.sessions
                    .retain(|session| !held.contains(&session.thread_id));
                Ok(ListedSessions {
                    page,
                    lister: ImportLister {
                        session_id: owner.session_id,
                        runtime_epoch: owner.runtime_epoch,
                    },
                })
            }
            _ => Err(NativeReadError::RecoveryRequired),
        }
    }

    pub fn read_import_history(
        &self,
        project: &SageProjectId,
        lister: &ImportLister,
        thread_id: &str,
    ) -> Result<(RuntimeOwner, String), NativeReadError> {
        let (owner, host) = self.import_runtime(project, Some(lister))?;
        let paged = self.read_turn_pages(
            &owner,
            &host,
            |cursor| NativeRead::ImportTurns {
                thread_id: thread_id.to_owned(),
                cursor,
            },
            true,
        )?;
        let history = ImportedHistory {
            turns: paged.turns,
            retention_limited: paged.truncated,
        };
        let json = history
            .encode_within_bounds()
            .ok_or(NativeReadError::TooLarge)?;
        Ok((owner, json))
    }

    pub fn import_config_dir(&self, harness_id: &str) -> Option<String> {
        self.registry.config_dir(harness_id)
    }

    pub fn import_binding_context(
        &self,
        harness_id: &str,
    ) -> Option<(String, String, Option<String>, String)> {
        if let Some(record) = self.registry.for_harness(harness_id)
            && let Ok(admitted) = self.registry.resolve(record.binding_id())
            && let Ok(caps) = admitted.supported_capabilities()
            && let Ok(caps_json) = serde_json::to_string(&caps)
        {
            let id = admitted.identity();
            let ver = (!id.harness_version.is_empty()).then(|| id.harness_version.to_owned());
            return Some((
                admitted.binding_id().to_owned(),
                id.binding_digest_hex.to_owned(),
                ver,
                caps_json,
            ));
        }
        offline_import_binding_context(harness_id)
    }

    pub fn scan_antigravity_import_sessions(
        &self,
        roots: &[PathBuf],
        cancel: &AtomicBool,
    ) -> Result<Vec<DiscoveredExternalSession>, ImportParserError> {
        let Some(binding) = self.registry.antigravity_admission().admitted() else {
            return Ok(Vec::new());
        };
        let sessions = scan_antigravity_sessions(&binding, roots, cancel).map_err(map_agy_error)?;
        Ok(sessions
            .into_iter()
            .map(|s| DiscoveredExternalSession {
                harness_id: "antigravity".to_owned(),
                binding_id: sage_binding_acp::ANTIGRAVITY_BINDING_ID.to_owned(),
                external_session_id: s.external_session_id,
                source_path: None,
                source_cwd: Some(s.cwd),
                title_hint: s.title,
                mtime_ms: s.updated_at_ms,
                size_bytes: 0,
            })
            .collect())
    }

    pub fn load_antigravity_import_sessions(
        &self,
        targets: &[DiscoveredExternalSession],
        cancel: &AtomicBool,
    ) -> Result<Vec<ParsedImportedSession>, ImportParserError> {
        if targets.is_empty() {
            return Ok(Vec::new());
        }
        let Some(binding) = self.registry.antigravity_admission().admitted() else {
            return Err(ImportParserError::Unsupported(
                "Antigravity is not admitted".into(),
            ));
        };
        let wire: Vec<AntigravityDiscoveredSession> = targets
            .iter()
            .map(|t| AntigravityDiscoveredSession {
                external_session_id: t.external_session_id.clone(),
                cwd: t.source_cwd.clone().unwrap_or_default(),
                title: t.title_hint.clone(),
                updated_at_ms: t.mtime_ms,
            })
            .collect();
        let loaded = load_antigravity_sessions(&binding, &wire, cancel).map_err(map_agy_error)?;
        Ok(loaded.into_iter().map(convert_agy_loaded).collect())
    }

    pub fn materialize_imported_session(
        &self,
        settings: &SettingsStore,
        project_id: Option<&str>,
        discovered: &DiscoveredExternalSession,
        parsed: ParsedImportedSession,
        include_deleted: bool,
    ) -> AppResult<(String, String, MaterializedImportOutcome)> {
        let (binding_id, binding_digest, version, caps_json) = self
            .import_binding_context(&discovered.harness_id)
            .ok_or_else(|| {
                AppError::InvalidRequest(format!("Unsupported harness '{}'", discovered.harness_id))
            })?;
        let title = parsed
            .title
            .clone()
            .or_else(|| discovered.title_hint.clone())
            .unwrap_or_else(|| "Imported session".to_owned());
        let cmd = super::import_parsers::worktree::build_materialize_command(
            discovered,
            parsed,
            (&binding_id, &binding_digest, version.as_deref(), &caps_json),
            include_deleted,
        );
        let (resolved_project, chat_id, outcome) = match project_id {
            Some(pid) => {
                let (cid, out) = self
                    .database
                    .create_materialized_import_chat(pid, &title, &cmd)?;
                (pid.to_owned(), cid, out)
            }
            None => self.database.create_unscoped_import_chat(&title, &cmd)?,
        };
        let mark_ms = now_millis().max(cmd.updated_at_ms);
        let _ = settings.set_done_at([(chat_id.as_str(), Some(mark_ms))]);
        let _ = settings.mark_chat_read(
            &ChatReadMark {
                chat_id: chat_id.clone(),
                read_through: mark_ms,
            },
            &[],
        );
        Ok((resolved_project, chat_id, outcome))
    }
}

fn map_agy_error(err: AntigravityImportError) -> ImportParserError {
    match err {
        AntigravityImportError::Cancelled => ImportParserError::Io(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            err.to_string(),
        )),
        AntigravityImportError::Unavailable(m) => ImportParserError::Unsupported(m),
        AntigravityImportError::Rpc(m) => ImportParserError::Malformed(m),
    }
}

fn convert_agy_loaded(s: AntigravityLoadedSession) -> ParsedImportedSession {
    let turns = s
        .turns
        .into_iter()
        .map(|t| ParsedImportedTurn {
            native_turn_id: t.native_turn_id,
            started_at_ms: t.started_at_ms,
            ended_at_ms: t.ended_at_ms,
            items: t
                .items
                .into_iter()
                .map(|i| ParsedImportedItem {
                    kind: i.kind,
                    lifecycle: i.lifecycle,
                    tool_state: i.tool_state,
                    payload: i.payload,
                })
                .collect(),
        })
        .collect();
    ParsedImportedSession {
        external_session_id: s.external_session_id,
        title: s.title,
        source_cwd: (!s.cwd.is_empty()).then_some(s.cwd),
        model_id: s.model_id,
        harness_version: None,
        created_at_ms: s.created_at_ms,
        updated_at_ms: s.updated_at_ms,
        truncated: s.truncated,
        turns,
    }
}

fn offline_import_binding_context(
    harness_id: &str,
) -> Option<(String, String, Option<String>, String)> {
    let base = |proto: &str| {
        RequiredText::new("protocolVersion", proto)
            .ok()
            .map(CapabilitySnapshotV1::new)
    };
    let (binding_id, caps) = match harness_id {
        "claude-code" => (
            "claude-code-sdk",
            CapabilitySnapshotV1 {
                resume_session: true,
                rewind: RewindCapability {
                    targets: RewindTargets::AnyUserMessage,
                    fork_at: true,
                    ..Default::default()
                },
                ..base("1")?
            },
        ),
        "codex" => (
            "codex-app-server",
            CapabilitySnapshotV1 {
                resume_session: true,
                rewind: RewindCapability {
                    targets: RewindTargets::AnyTurn,
                    fork_at: true,
                    ..Default::default()
                },
                ..base(sage_acp_protocol::codex_protocol::PINNED_PROTOCOL_IDENTITY)?
            },
        ),
        "antigravity" => (
            sage_binding_acp::ANTIGRAVITY_BINDING_ID,
            CapabilitySnapshotV1 {
                resume_session: true,
                load_session: true,
                native_session_import: true,
                rewind: RewindCapability::latest_fork(false),
                ..base("1")?
            },
        ),
        "pi" => (
            "pi-rpc",
            CapabilitySnapshotV1 {
                resume_session: true,
                rewind: RewindCapability {
                    targets: RewindTargets::AnyUserMessage,
                    fork_at: true,
                    ..Default::default()
                },
                ..base("pi-rpc")?
            },
        ),
        _ => return None,
    };
    let digest: [u8; 32] = Sha256::digest(format!("sage-import-offline:{binding_id}")).into();
    Some((
        binding_id.to_owned(),
        hex(&digest),
        None,
        serde_json::to_string(&caps).ok()?,
    ))
}
