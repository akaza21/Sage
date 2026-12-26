use std::sync::Mutex;

use sage_acp_protocol::{
    contract::{ProjectGeneration, RuntimeEpoch, SageProjectId, SageRootId},
    intent::ModelId,
};
use sage_binding_codex::{CodexAccountSnapshot, CodexDiscoveryContent, CodexDiscoveryRunError};
use sage_core::sync::lock;
use sage_domain::harness::ModelOption;
use sage_project::ProjectRootAuthority;

use super::super::CodexSessionError;
use crate::ipc::{CodexDiscoveryAccount, CodexDiscoveryResponse, GetCodexDiscoveryRequest};

#[derive(Clone)]
pub(super) struct CacheScope {
    pub(super) project_id: SageProjectId,
    pub(super) project_generation: ProjectGeneration,
    pub(super) root_id: SageRootId,
    root_identity: [u8; 24],
}

impl CacheScope {
    pub(super) fn of(root: &ProjectRootAuthority) -> Self {
        let (project_id, project_generation, root_id) = root.scope();
        Self {
            project_id: project_id.clone(),
            project_generation,
            root_id: root_id.clone(),
            root_identity: root.identity_bytes(),
        }
    }

    pub(super) fn same_root(&self, other: &Self) -> bool {
        self.project_id == other.project_id
            && self.root_id == other.root_id
            && self.root_identity == other.root_identity
    }
}

struct CachedDiscovery {
    scope: CacheScope,
    binding_digest: [u8; 32],
    response: CodexDiscoveryResponse,
}

#[derive(Default)]
pub(super) struct DiscoveryCache(Mutex<Option<CachedDiscovery>>);

impl DiscoveryCache {
    pub(super) fn clear(&self) {
        *lock(&self.0) = None;
    }

    pub(super) fn response_for(
        &self,
        scope: &CacheScope,
        binding_digest: [u8; 32],
    ) -> Option<CodexDiscoveryResponse> {
        let entry = lock(&self.0);
        let cached = entry.as_ref()?;
        (cached.scope.same_root(scope) && cached.binding_digest == binding_digest).then(|| {
            CodexDiscoveryResponse {
                project_generation: scope.project_generation,
                ..cached.response.clone()
            }
        })
    }

    pub(super) fn session_response(
        &self,
        root: &ProjectRootAuthority,
        binding_id: &str,
        binding_digest: [u8; 32],
        model: Option<&ModelId>,
    ) -> Result<CodexDiscoveryResponse, CodexSessionError> {
        root.revalidate().map_err(|_| CodexSessionError::Intent)?;
        let response = self
            .response_for(&CacheScope::of(root), binding_digest)
            .filter(|response| response.binding_id.as_str() == binding_id)
            .ok_or(CodexSessionError::Intent)?;
        if response.account == CodexDiscoveryAccount::SignedOut {
            return Err(CodexSessionError::SignInRequired);
        }
        if model.is_some_and(|model| !response.models.iter().any(|entry| &entry.id == model)) {
            return Err(CodexSessionError::ModelGone);
        }
        Ok(response)
    }

    pub(super) fn publish_if_current(
        &self,
        scope: CacheScope,
        binding_digest: [u8; 32],
        response: &CodexDiscoveryResponse,
        is_current: impl FnOnce() -> bool,
        published: impl FnOnce(),
    ) -> Result<(), CodexDiscoveryRunError> {
        let mut entry = lock(&self.0);
        if !is_current() {
            return Err(CodexDiscoveryRunError::Drift);
        }
        *entry = Some(CachedDiscovery {
            scope,
            binding_digest,
            response: response.clone(),
        });
        published();
        Ok(())
    }
}

pub(super) fn response_from(
    request: &GetCodexDiscoveryRequest,
    scope: &CacheScope,
    runtime_epoch: RuntimeEpoch,
    content: &CodexDiscoveryContent,
    account_read_started_at: i64,
) -> CodexDiscoveryResponse {
    CodexDiscoveryResponse {
        project_id: scope.project_id.clone(),
        project_generation: scope.project_generation,
        root_id: scope.root_id.clone(),
        binding_id: request.binding_id.clone(),
        runtime_epoch,
        account_read_started_at,
        account: match content.account {
            CodexAccountSnapshot::ManagedChatgpt => CodexDiscoveryAccount::ManagedChatgpt,
            CodexAccountSnapshot::ApiKey => CodexDiscoveryAccount::ApiKey,
            CodexAccountSnapshot::ProviderManaged => CodexDiscoveryAccount::ProviderManaged,
            CodexAccountSnapshot::SignedOut => CodexDiscoveryAccount::SignedOut,
        },
        models: content.models.clone(),
        default_model_id: content.default_model_id.clone(),
    }
}

pub(super) fn launchable_models(response: &CodexDiscoveryResponse) -> Option<Vec<ModelOption>> {
    (response.account != CodexDiscoveryAccount::SignedOut)
        .then(|| response.models.iter().map(Into::into).collect())
}
