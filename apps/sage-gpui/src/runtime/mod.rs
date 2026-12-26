//! Pure-Rust GPUI workbench runtime facade backed by `sage_host_runtime::LocalHostEngine`
//! and `InProcessHostBackend`, plus local-only UI/voice/password-vault state.

mod acp;
mod attachment_names;
mod chats;
mod event_batch;
mod external_vault;
mod git;
mod git_extra;
mod host_router;
mod host_router_acp;
mod host_router_artifacts;
mod host_router_chats;
mod host_router_git;
mod host_router_repo;
mod host_router_threads;
mod host_router_turns;
mod host_router_workspace;
mod host_router_workspace_search;
mod passwords;
mod preferences;
mod remote_hosts;
mod voice;
mod workspace;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use sage_core::error::AppResult;
use sage_domain::harness::{HarnessDefinition, ModelOption};
use sage_domain::project::BootstrapSnapshot;
use sage_host_protocol::event::{
    HostEvent, HostEventEnvelope, WireArtifactChange, WireArtifactsNotice,
};
use sage_host_protocol::id::HostId;
use sage_host_runtime::{HostRunMode, InProcessHostBackend, LocalHostEngine};
use sage_remote_transport::host_manager::HostManager;
use sage_resource_monitor::ResourceSnapshot;
use sage_workbench_store::SettingsStore;
use sage_workspace::Workspace;
use tokio::sync::broadcast;
use tokio::task::AbortHandle;

pub use self::attachment_names::{AttachmentNameStore, MAX_REMEMBERED_IMAGE_NAMES};
pub use self::event_batch::{coalesce_backend_events, coalesce_runtime_events};
pub use self::git::ProjectWorktree;
pub use self::host_router_chats::{RewindChatArgs, RewindChatOutcome};
pub use self::host_router_threads::{
    CarriedSummaryInputs, ChatSelectionMeta, ThreadSummaryInputs, ThreadSummarySource,
    listed_threads_from_bootstrap,
};
pub use self::host_router_turns::clamp_access_mode_to_host_max;
pub use self::passwords::{
    CredentialSource, ExternalCliStatus, ExternalVaultProvider, OriginCredential,
    exact_autofill_origin, probe_external_vault_clis,
};
pub use self::preferences::default_os_sage_profile_dir;
pub use self::remote_hosts::{
    HostTestOutcome, friendly_connect_error, to_store_arch, to_store_os, to_wire_route,
};
pub use self::voice::VoiceProgressDto;
#[cfg(windows)]
pub(crate) use self::voice::shutdown_limit;
pub use sage_core::artifacts::{
    ArtifactAnnotation, ArtifactKind, ArtifactRecord, ArtifactSummary, CreateAnnotationInput,
    CreateArtifactInput,
};
pub use sage_host_runtime::{
    AGENT_IS_WORKING, ChatTurn, EffortSelection, FileQuery, HarnessSignInAction,
    MAX_EXPLORER_ENTRIES, MAX_GIT_CHANGES, MAX_SEARCH_MATCHES, ModelSelection, Picture,
    ReplaceReport, ReplacedFile, SaveFirst, SearchHit, SendPromptRequest, SessionReusePlan,
    SlashCommandEntry, SteerTurnRequest, VerifiedHarnessBinary, WorktreeUsers,
    build_command_prompt, next_file_search, plan_session_reuse, same_binding, select_effort_option,
    select_model_option, validate_safe_svg_bytes,
};
pub(crate) use sage_host_runtime::{FORGETS_EARLIER_MESSAGES, diff_line};

const EVENT_CHANNEL_CAPACITY: usize = 256;

#[derive(Debug, Clone)]
pub enum BackendEvent {
    ProjectionChanged {
        project_id: String,
        chat_id: String,
    },
    ArtifactsChanged {
        project_id: String,
        chat_id: String,
    },
    ArtifactsNotice(sage_acp_service::ArtifactsNotice),
    SubthreadsChanged {
        project_id: String,
        parent_chat_id: String,
    },
    OpenRequestsChanged,
    Resync,
    HarnessesUpdated,
    HarnessRefreshFinished {
        error: Option<String>,
    },
    HarnessModelsReady {
        harness_id: String,
        models: Vec<ModelOption>,
    },
    CommandsChanged,
    PinnedAppsChanged,
    RepoStateChanged {
        project_id: Option<String>,
    },
    QuotaUpdated(sage_db::provider_usage::ProviderUsageSummary),
    QuotaProbeFinished {
        summary: Option<sage_db::provider_usage::ProviderUsageSummary>,
        error: Option<String>,
    },
    VoiceProgress(VoiceProgressDto),
    VoiceDownloadFinished(Result<(), String>),
    VoiceDictationEvent {
        session_id: String,
        target_chat_id: String,
        text: String,
        stable_text: String,
        unstable_tail: String,
        is_final: bool,
    },
    VoiceDictationEnded {
        session_id: String,
        error: Option<String>,
    },
    SteerAccepted {
        chat_id: String,
        queue_id: u64,
    },
    SteerFallback {
        chat_id: String,
        queue_id: u64,
    },
    SendFailed {
        chat_id: String,
        prompt: String,
        error: String,
    },
    Toast {
        message: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone)]
pub enum RuntimeEvent {
    Host(HostEventEnvelope),
    Local(BackendEvent),
}

#[derive(Clone)]
pub struct BackendRuntime {
    inner: Arc<RuntimeInner>,
}

struct RuntimeInner {
    engine: Arc<LocalHostEngine>,
    backend: Arc<InProcessHostBackend>,
    pub(super) host_manager: Arc<HostManager>,
    pub(super) remote_hosts: remote_hosts::RemoteHostClientState,
    attachment_names: attachment_names::ProfileAttachmentNames,
    passwords: sage_browser::PasswordsState,
    browsing_history: sage_browser::BrowsingHistory,
    vault_provider: Mutex<ExternalVaultProvider>,
    voice: Arc<voice::VoiceManager>,
    events: broadcast::Sender<BackendEvent>,
    runtime_events: broadcast::Sender<RuntimeEvent>,
    bridge_abort: Mutex<Option<AbortHandle>>,
}

impl Drop for RuntimeInner {
    fn drop(&mut self) {
        self.remote_hosts.shutdown_all();
        if let Some(abort) = self
            .bridge_abort
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            abort.abort();
        }
    }
}

impl BackendRuntime {
    pub fn open_in(profile_dir: PathBuf) -> AppResult<Self> {
        let engine = Arc::new(LocalHostEngine::open_in(
            profile_dir.clone(),
            HostRunMode::InProcess,
        )?);
        let backend = Arc::new(InProcessHostBackend::new(Arc::clone(&engine)));
        let (events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let (runtime_events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        let passwords = sage_browser::PasswordsState::new(&profile_dir.join("passwords"));
        let browsing_history = sage_browser::BrowsingHistory::open(
            profile_dir.join(sage_browser::BROWSING_HISTORY_FILE_NAME),
        );
        let vault_provider = Mutex::new(passwords::load_vault_provider(&profile_dir));
        let attachment_names = attachment_names::ProfileAttachmentNames::default();
        let voice = Arc::new(voice::VoiceManager::new(&profile_dir, events.clone()));

        let bridge = engine.tokio_handle().spawn({
            let engine = Arc::clone(&engine);
            let tx = events.clone();
            let rtx = runtime_events.clone();
            let mut rx = engine.subscribe();
            async move {
                loop {
                    match rx.recv().await {
                        Ok(seq_ev) => {
                            let _ = rtx.send(RuntimeEvent::Host(HostEventEnvelope {
                                host_id: HostId::Local,
                                event: seq_ev.event.clone(),
                            }));
                            if let Some(mapped) = map_host_event(&engine, seq_ev.event) {
                                let _ = tx.send(mapped);
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            let _ = rtx.send(RuntimeEvent::Host(HostEventEnvelope {
                                host_id: HostId::Local,
                                event: HostEvent::Resync,
                            }));
                            let _ = tx.send(BackendEvent::Resync);
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        });

        let host_manager = Arc::new(HostManager::new());
        remote_hosts::hydrate_host_manager(engine.settings(), &host_manager);
        let remote_hosts = remote_hosts::RemoteHostClientState::new();

        Ok(Self {
            inner: Arc::new(RuntimeInner {
                engine,
                backend,
                host_manager,
                remote_hosts,
                attachment_names,
                passwords,
                browsing_history,
                vault_provider,
                voice,
                events,
                runtime_events,
                bridge_abort: Mutex::new(Some(bridge.abort_handle())),
            }),
        })
    }

    pub fn engine(&self) -> &Arc<LocalHostEngine> {
        &self.inner.engine
    }

    pub fn backend(&self) -> &Arc<InProcessHostBackend> {
        &self.inner.backend
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BackendEvent> {
        self.inner.events.subscribe()
    }

    pub fn subscribe_runtime_events(&self) -> broadcast::Receiver<RuntimeEvent> {
        self.inner.runtime_events.subscribe()
    }

    pub fn browsing_history(&self) -> sage_browser::BrowsingHistory {
        self.inner.browsing_history.clone()
    }

    pub fn emit(&self, event: BackendEvent) {
        let _ = self
            .inner
            .runtime_events
            .send(RuntimeEvent::Local(event.clone()));
        let _ = self.inner.events.send(event);
    }

    pub fn emit_host_event(&self, envelope: HostEventEnvelope) {
        let _ = self.inner.runtime_events.send(RuntimeEvent::Host(envelope));
    }

    pub fn profile_dir(&self) -> &Path {
        self.inner.engine.profile_dir()
    }

    pub fn browser_profile_dir(&self) -> PathBuf {
        self.profile_dir().join("browser-profile")
    }

    pub fn settings(&self) -> &SettingsStore {
        self.inner.engine.settings()
    }

    pub fn passwords(&self) -> &sage_browser::PasswordsState {
        &self.inner.passwords
    }

    pub fn tokio_handle(&self) -> tokio::runtime::Handle {
        self.inner.engine.tokio_handle()
    }

    pub fn bootstrap(&self) -> AppResult<BootstrapSnapshot> {
        self.inner.engine.bootstrap()
    }

    pub fn harness_definitions(&self) -> Vec<HarnessDefinition> {
        self.inner.engine.harness_definitions()
    }

    pub fn sample_resources(&self) -> ResourceSnapshot {
        self.inner.engine.sample_resources()
    }

    pub fn workspace_for_root(&self, project_id: &str, root_id: &str) -> AppResult<Workspace> {
        self.inner.engine.workspace_for_root(project_id, root_id)
    }

    pub fn primary_workspace(&self, project_id: &str) -> AppResult<Workspace> {
        self.inner.engine.primary_workspace(project_id)
    }
}

pub(crate) fn wire_to_artifacts_notice(
    notice: WireArtifactsNotice,
) -> sage_acp_service::ArtifactsNotice {
    let change = match notice.change {
        WireArtifactChange::Writing { artifact } => {
            sage_acp_service::ArtifactChange::Writing(sage_acp_core::UnsavedArtifact {
                tool_call_id: artifact.tool_call_id,
                artifact_id: artifact.artifact_id,
                title: artifact.title,
                kind: artifact
                    .kind
                    .as_deref()
                    .and_then(|k| ArtifactKind::parse(k).ok()),
                language: artifact.language,
                content: artifact.content,
                open: artifact.open,
                is_patch: artifact.is_patch,
            })
        }
        WireArtifactChange::Saved {
            artifact_id,
            version,
        } => sage_acp_service::ArtifactChange::Saved {
            artifact_id,
            version,
        },
        WireArtifactChange::Refused => sage_acp_service::ArtifactChange::Refused,
    };
    sage_acp_service::ArtifactsNotice {
        project_id: notice.project_id,
        chat_id: notice.chat_id,
        change,
    }
}

fn map_host_event(engine: &LocalHostEngine, event: HostEvent) -> Option<BackendEvent> {
    macro_rules! same {
        ($($v:ident { $($f:ident),* }),* $(,)?) => {
            match event {
                $(HostEvent::$v { $($f),* } => Some(BackendEvent::$v { $($f),* }),)*
                HostEvent::ArtifactsNotice(wire) => Some(BackendEvent::ArtifactsNotice(wire_to_artifacts_notice(wire))),
                HostEvent::OpenRequestsChanged => Some(BackendEvent::OpenRequestsChanged),
                HostEvent::Resync => Some(BackendEvent::Resync),
                HostEvent::HarnessesUpdated => Some(BackendEvent::HarnessesUpdated),
                HostEvent::CommandsChanged => Some(BackendEvent::CommandsChanged),
                HostEvent::PinnedAppsChanged => Some(BackendEvent::PinnedAppsChanged),
                HostEvent::QuotaUpdated(_) => engine.provider_usage().map(BackendEvent::QuotaUpdated),
                HostEvent::QuotaProbeFinished { summary, error } => Some(BackendEvent::QuotaProbeFinished { summary: summary.and_then(|_| engine.provider_usage()), error }),
                HostEvent::OpenExternalUrl { .. } | HostEvent::RemotePortsChanged { .. } | HostEvent::TerminalEnded { .. } | HostEvent::CloneProgress { .. } | HostEvent::BrowserMcpCommand { .. } | HostEvent::BrowserTabLifecycle { .. } | HostEvent::HostShuttingDown { .. } => None,
            }
        };
    }
    same!(
        ProjectionChanged {
            project_id,
            chat_id
        },
        ArtifactsChanged {
            project_id,
            chat_id
        },
        SubthreadsChanged {
            project_id,
            parent_chat_id
        },
        HarnessRefreshFinished { error },
        HarnessModelsReady { harness_id, models },
        RepoStateChanged { project_id },
        SteerAccepted { chat_id, queue_id },
        SteerFallback { chat_id, queue_id },
        SendFailed {
            chat_id,
            prompt,
            error
        },
        Toast { message, is_error },
    )
}
