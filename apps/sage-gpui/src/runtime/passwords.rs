//! Password vault runtime seam: local DPAPI/AES-256-GCM vault facade, provider
//! persistence, exact-origin credential lookup, and clipboard expiry scheduling.

use std::path::Path;

use sage_browser::{
    CLIPBOARD_CLEAR_AFTER, PasswordSecret, PasswordsOverview, clipboard_clear_due, expire_clipboard,
};

pub use super::external_vault::{
    CredentialSource, ExternalVaultProvider, OriginCredential, exact_autofill_origin,
};
use super::external_vault::{
    find_binary_on_path, list_external_for_origin, resolve_external_secret,
};
use super::{BackendEvent, BackendRuntime};

const VAULT_PROVIDER_FILE: &str = "vault-provider.txt";
const MAX_ORIGIN_CREDENTIALS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalCliStatus {
    pub provider: ExternalVaultProvider,
    pub available: bool,
    pub binary_path: Option<String>,
}

/// Non-blocking `PATH` lookup for `op`, `bw`, and `rbw` (spawns no shell).
pub fn probe_external_vault_clis() -> Vec<ExternalCliStatus> {
    ExternalVaultProvider::ALL
        .into_iter()
        .filter(|p| p.binary_name().is_some())
        .map(|provider| {
            let found = provider.binary_name().and_then(find_binary_on_path);
            ExternalCliStatus {
                provider,
                available: found.is_some(),
                binary_path: found.map(|p| p.display().to_string()),
            }
        })
        .collect()
}

pub(super) fn load_vault_provider(profile_dir: &Path) -> ExternalVaultProvider {
    std::fs::read_to_string(profile_dir.join(VAULT_PROVIDER_FILE))
        .map(|raw| ExternalVaultProvider::from_persisted(&raw))
        .unwrap_or_default()
}

impl BackendRuntime {
    pub fn vault_provider(&self) -> ExternalVaultProvider {
        *self
            .inner
            .vault_provider
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn set_vault_provider(&self, provider: ExternalVaultProvider) -> Result<(), String> {
        *self
            .inner
            .vault_provider
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = provider;
        std::fs::write(
            self.inner.profile_dir.join(VAULT_PROVIDER_FILE),
            provider.id(),
        )
        .map_err(|err| format!("Failed to save password provider preference: {err}"))
    }

    pub fn list_credentials_for_origin(
        &self,
        page_url: &str,
    ) -> Result<Vec<OriginCredential>, String> {
        let Some((exact_origin, _)) = exact_autofill_origin(page_url) else {
            return Err("Autofill requires an https:// or localhost/127.0.0.1 page.".to_owned());
        };
        let mut results = Vec::new();
        let mut local_err = None;
        if self.passwords().supported() {
            match self.passwords().overview(&exact_origin) {
                Ok(PasswordsOverview::Ready(page)) => {
                    results.extend(
                        page.entries
                            .into_iter()
                            .filter(|e| e.origin == exact_origin)
                            .map(|e| OriginCredential {
                                id: e.id,
                                origin: e.origin,
                                username: e.username,
                                source: CredentialSource::LocalVault,
                            }),
                    );
                }
                Ok(PasswordsOverview::Unsupported) => {}
                Err(err) => local_err = Some(err.to_string()),
            }
        }
        let provider = self.vault_provider();
        if let Some(binary) = provider.binary_name().and_then(find_binary_on_path) {
            match list_external_for_origin(provider, &binary, &exact_origin) {
                Ok(ext) => results.extend(ext),
                Err(err) if results.is_empty() => return Err(err),
                Err(_) => {}
            }
        }
        if results.is_empty()
            && let Some(err) = local_err
        {
            return Err(err);
        }
        results.truncate(MAX_ORIGIN_CREDENTIALS);
        Ok(results)
    }

    pub fn resolve_secret_for_autofill(
        &self,
        cred: &OriginCredential,
    ) -> Result<(String, PasswordSecret), String> {
        match cred.source {
            CredentialSource::LocalVault => Ok((
                cred.username.clone(),
                self.passwords()
                    .password(&cred.id)
                    .map_err(|e| e.to_string())?,
            )),
            CredentialSource::External(provider) => resolve_external_secret(provider, cred),
        }
    }

    pub fn schedule_password_clipboard_clear(&self, generation: u64) {
        let (pending, rt) = (self.passwords().pending_clear(), self.clone());
        let handle = self.tokio_handle().spawn(async move {
            tokio::time::sleep(CLIPBOARD_CLEAR_AFTER).await;
            let _ = tokio::task::spawn_blocking(move || {
                expire_clipboard(
                    || clipboard_clear_due(&pending, Some(generation)),
                    |w| {
                        rt.emit(BackendEvent::Toast {
                            message: w.to_owned(),
                            is_error: true,
                        })
                    },
                );
            })
            .await;
        });
        self.passwords()
            .replace_copy_expiry(generation, handle.abort_handle());
    }
}
