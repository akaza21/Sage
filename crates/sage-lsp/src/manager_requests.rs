use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use lsp_types::{
    CodeActionResponse, CompletionContext, CompletionResponse, DocumentSymbolResponse,
    GotoDefinitionResponse, Hover, Position, Range, TextDocumentContentChangeEvent,
    TextDocumentSyncKind,
};

use crate::catalog::{LspActivationMode, ServerId, linter_allowed, spec_for};
use crate::client::CancelHandle;
use crate::diagnostics::DiagnosticSource;
use crate::error::{LspError, Result};
use crate::manager::LspManager;
use crate::manager_types::{DocumentChange, OpenDoc, ServerKey};
use crate::uri::{canonical_uri_key, path_to_uri_in_roots};

impl LspManager {
    pub fn set_project_tool_enabled(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        enabled: bool,
    ) {
        let key = ServerKey::new(workspace_root, server_id);
        let mut opt_ins = self
            .project_opt_ins
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if enabled {
            opt_ins.insert(key);
        } else {
            opt_ins.remove(&key);
            drop(opt_ins);
            self.lint_runner
                .cancel_workspace_tool(workspace_root, server_id);
            self.diagnostics
                .clear_source_for_workspace(workspace_root, DiagnosticSource::Lint(server_id));
        }
    }

    pub fn is_project_tool_enabled(&self, workspace_root: &Path, server_id: ServerId) -> bool {
        let key = ServerKey::new(workspace_root, server_id);
        self.project_opt_ins
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&key)
    }

    pub fn can_run_linter(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        mode: LspActivationMode,
    ) -> bool {
        if self.is_server_disabled(server_id) {
            return false;
        }
        let key = ServerKey::new(workspace_root, server_id);
        let opted_in = self
            .project_opt_ins
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&key);
        let started = self
            .explicitly_started
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&key);
        linter_allowed(mode, spec_for(server_id), true, opted_in, started)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "document open coordinates workspace, server, policy mode, path, language, and content"
    )]
    pub async fn open_document(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        mode: LspActivationMode,
        user_initiated: bool,
        file_path: &Path,
        language_id: &str,
        text: String,
    ) -> Result<()> {
        Self::admit_document(&text)?;
        let key = ServerKey::new(workspace_root, server_id);
        let uri = path_to_uri_in_roots(file_path, &[workspace_root])?;
        let uri_key = canonical_uri_key(&uri);
        let client = self.get_or_spawn_client(&key, mode, user_initiated).await?;

        let (is_first, version) = {
            let mut st = self.state.lock().await;
            let seq = self.next_seq();
            let entry = st.servers.get_mut(&key).ok_or(LspError::ServerNotRunning {
                server: server_id.id(),
            })?;
            entry.last_used_seq = seq;
            entry.last_tab_closed_at = None;
            let doc = entry
                .open_docs
                .entry(uri_key.clone())
                .or_insert_with(|| OpenDoc {
                    uri: uri.clone(),
                    ref_count: 0,
                    version: 1,
                });
            doc.ref_count = doc.ref_count.saturating_add(1);
            let is_first = doc.ref_count == 1;
            doc.version = doc.version.saturating_add(i32::from(!is_first));
            (is_first, doc.version)
        };

        let sent = if is_first {
            self.diagnostics.set_file_open(workspace_root, &uri, true);
            client
                .did_open(uri.clone(), language_id.to_owned(), version, text)
                .await
        } else {
            let whole = TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text,
            };
            client.did_change(uri.clone(), version, vec![whole]).await
        };
        if sent.is_err() {
            let mut st = self.state.lock().await;
            if let Some(entry) = st.servers.get_mut(&key)
                && let Some(doc) = entry.open_docs.get_mut(&uri_key)
            {
                doc.ref_count = doc.ref_count.saturating_sub(1);
                if doc.ref_count == 0 {
                    entry.open_docs.remove(&uri_key);
                    self.diagnostics.set_file_open(workspace_root, &uri, false);
                    if entry.open_docs.is_empty() {
                        entry.last_tab_closed_at = Some(Instant::now());
                    }
                }
            }
        }
        sent
    }

    async fn bump_open_doc_version(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        file_path: &Path,
    ) -> Result<(Arc<crate::client::LspClient>, i32, lsp_types::Uri)> {
        let key = ServerKey::new(workspace_root, server_id);
        let uri = path_to_uri_in_roots(file_path, &[workspace_root])?;
        let uri_key = canonical_uri_key(&uri);
        let mut st = self.state.lock().await;
        let seq = self.next_seq();
        let entry = st.servers.get_mut(&key).ok_or(LspError::ServerNotRunning {
            server: server_id.id(),
        })?;
        entry.last_used_seq = seq;
        let doc = entry
            .open_docs
            .get_mut(&uri_key)
            .ok_or(LspError::InvalidUri(format!(
                "document not open in {}: {uri_key}",
                server_id.id()
            )))?;
        doc.version = doc.version.saturating_add(1);
        Ok((Arc::clone(&entry.client), doc.version, doc.uri.clone()))
    }

    pub async fn change_document(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        file_path: &Path,
        change: DocumentChange,
    ) -> Result<()> {
        if let Some(full) = &change.full_text {
            Self::admit_document(full)?;
        }
        let (client, version, norm_uri) = self
            .bump_open_doc_version(workspace_root, server_id, file_path)
            .await?;
        let event = match (client.sync_kind(), change.range, change.full_text) {
            (TextDocumentSyncKind::INCREMENTAL, Some(range), _) => TextDocumentContentChangeEvent {
                range: Some(range),
                range_length: None,
                text: change.text,
            },
            (_, _, Some(full)) => TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: full,
            },
            (_, _, None) => TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: change.text,
            },
        };
        client.did_change(norm_uri, version, vec![event]).await
    }

    /// Sends an ordered batch of incremental edits in one `didChange` notification
    /// (single version increment) for `INCREMENTAL` servers, or falls back to
    /// `full_text` for `FULL`-sync servers (#1404).
    pub async fn change_document_edits(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        file_path: &Path,
        batch: crate::manager_types::DocumentChangeBatch,
    ) -> Result<()> {
        if let Some(full) = &batch.full_text {
            Self::admit_document(full)?;
        }
        if batch.incremental_edits.is_empty() && batch.full_text.is_none() {
            return Ok(());
        }
        let (client, version, norm_uri) = self
            .bump_open_doc_version(workspace_root, server_id, file_path)
            .await?;
        let events = if client.sync_kind() == TextDocumentSyncKind::INCREMENTAL
            && !batch.incremental_edits.is_empty()
        {
            batch
                .incremental_edits
                .into_iter()
                .map(|edit| TextDocumentContentChangeEvent {
                    range: Some(edit.range),
                    range_length: None,
                    text: edit.text,
                })
                .collect()
        } else if let Some(full) = batch.full_text {
            vec![TextDocumentContentChangeEvent {
                range: None,
                range_length: None,
                text: full,
            }]
        } else {
            return Err(LspError::Rpc {
                code: -32602,
                message: "full_text is required when server does not advertise incremental sync"
                    .to_owned(),
            });
        };
        client.did_change(norm_uri, version, events).await
    }

    pub async fn save_document(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        file_path: &Path,
        text: Option<String>,
    ) -> Result<()> {
        let key = ServerKey::new(workspace_root, server_id);
        let uri = path_to_uri_in_roots(file_path, &[workspace_root])?;
        let client = self.running_client(&key).await?;
        let (supports_save, include_text) = client.save_options();
        if !supports_save {
            return Ok(());
        }
        client.did_save(uri, text.filter(|_| include_text)).await
    }

    pub async fn close_document(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        file_path: &Path,
    ) -> Result<()> {
        let key = ServerKey::new(workspace_root, server_id);
        let uri = path_to_uri_in_roots(file_path, &[workspace_root])?;
        let uri_key = canonical_uri_key(&uri);

        let close_target = {
            let mut st = self.state.lock().await;
            let Some(entry) = st.servers.get_mut(&key) else {
                return Ok(());
            };
            let Some(doc) = entry.open_docs.get_mut(&uri_key) else {
                return Ok(());
            };
            doc.ref_count = doc.ref_count.saturating_sub(1);
            if doc.ref_count == 0 {
                let removed = entry.open_docs.remove(&uri_key);
                if entry.open_docs.is_empty() {
                    entry.last_tab_closed_at = Some(Instant::now());
                }
                removed.map(|d| (Arc::clone(&entry.client), d.uri))
            } else {
                None
            }
        };

        if let Some((client, doc_uri)) = close_target {
            self.diagnostics
                .set_file_open(workspace_root, &doc_uri, false);
            client.did_close(doc_uri).await?;
        }
        Ok(())
    }

    pub async fn hover(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        file_path: &Path,
        position: Position,
        cancel: Option<&CancelHandle>,
    ) -> Result<Option<Hover>> {
        let key = ServerKey::new(workspace_root, server_id);
        let client = self.running_client(&key).await?;
        client
            .hover(
                path_to_uri_in_roots(file_path, &[workspace_root])?,
                position,
                cancel,
            )
            .await
    }

    pub async fn definition(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        file_path: &Path,
        position: Position,
        cancel: Option<&CancelHandle>,
    ) -> Result<Option<GotoDefinitionResponse>> {
        let key = ServerKey::new(workspace_root, server_id);
        let client = self.running_client(&key).await?;
        client
            .definition(
                path_to_uri_in_roots(file_path, &[workspace_root])?,
                position,
                cancel,
            )
            .await
    }

    pub async fn completion(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        file_path: &Path,
        position: Position,
        context: Option<CompletionContext>,
        cancel: Option<&CancelHandle>,
    ) -> Result<Option<CompletionResponse>> {
        let key = ServerKey::new(workspace_root, server_id);
        let client = self.running_client(&key).await?;
        client
            .completion(
                path_to_uri_in_roots(file_path, &[workspace_root])?,
                position,
                context,
                cancel,
            )
            .await
    }

    pub async fn code_action(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        file_path: &Path,
        range: Range,
        diagnostics: Vec<lsp_types::Diagnostic>,
        cancel: Option<&CancelHandle>,
    ) -> Result<Option<CodeActionResponse>> {
        let key = ServerKey::new(workspace_root, server_id);
        let client = self.running_client(&key).await?;
        client
            .code_action(
                path_to_uri_in_roots(file_path, &[workspace_root])?,
                range,
                diagnostics,
                cancel,
            )
            .await
    }

    pub async fn document_symbol(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        file_path: &Path,
        cancel: Option<&CancelHandle>,
    ) -> Result<Option<DocumentSymbolResponse>> {
        let key = ServerKey::new(workspace_root, server_id);
        let client = self.running_client(&key).await?;
        client
            .document_symbol(path_to_uri_in_roots(file_path, &[workspace_root])?, cancel)
            .await
    }

    pub async fn cancel_request(
        &self,
        workspace_root: &Path,
        server_id: ServerId,
        request_id: i32,
    ) -> Result<()> {
        let key = ServerKey::new(workspace_root, server_id);
        let client = self.running_client(&key).await?;
        client.cancel_request(request_id).await
    }
}
