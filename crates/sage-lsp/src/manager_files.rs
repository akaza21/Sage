use std::path::{Path, PathBuf};
use std::sync::Arc;

use lsp_types::{DidChangeWatchedFilesParams, FileChangeType, FileEvent};

use crate::catalog::servers_for_path;
use crate::client::LspClient;
use crate::diagnostics::DiagnosticSource;
use crate::manager::LspManager;
use crate::manager_types::LspEvent;
use crate::uri::{path_to_uri_in_roots, workspace_root_key};

impl LspManager {
    pub async fn files_changed(&self, workspace_root: &Path, files: &[(PathBuf, FileChangeType)]) {
        for (path, _) in files
            .iter()
            .filter(|(_, how)| *how == FileChangeType::DELETED)
        {
            self.forget_lint_of(workspace_root, path);
        }
        let ws_key = workspace_root_key(workspace_root);
        let clients: Vec<Arc<LspClient>> = {
            let st = self.state.lock().await;
            let here = st
                .servers
                .iter()
                .filter(|(key, _)| key.workspace_key == ws_key);
            here.map(|(_, entry)| Arc::clone(&entry.client)).collect()
        };
        if clients.is_empty() {
            return;
        }
        let changes = files
            .iter()
            .filter_map(|(path, how)| {
                let uri = path_to_uri_in_roots(path, &[workspace_root]).ok()?;
                Some(FileEvent::new(uri, *how))
            })
            .collect();
        let params = DidChangeWatchedFilesParams { changes };
        for client in clients {
            let _ = client
                .notify("workspace/didChangeWatchedFiles", Some(&params))
                .await;
        }
    }

    fn forget_lint_of(&self, workspace_root: &Path, path: &Path) {
        let Ok(uri) = path_to_uri_in_roots(path, &[workspace_root]) else {
            return;
        };
        let stored = self.diagnostics.file_diagnostics(workspace_root, &uri);
        for spec in servers_for_path(path) {
            let source = DiagnosticSource::Lint(spec.id);
            if stored.iter().all(|item| item.source != source) {
                continue;
            }
            let store = &self.diagnostics;
            let _ = self.events_tx.send(LspEvent::DiagnosticsUpdated {
                workspace_root: workspace_root.to_path_buf(),
                uri: uri.clone(),
                server_id: spec.id,
                revision: store.clear_source_for_file(workspace_root, &uri, source),
            });
        }
    }
}
