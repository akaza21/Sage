//! Bounded workspace path classification helpers for `LocalHostEngine`.

use std::path::{Path, PathBuf};

use sage_core::error::AppResult;
use sage_host_protocol::rpc::WorkspacePathClass;
use sage_workbench_store::ProjectRegistryStore;

use crate::local_engine::LocalHostEngine;

const MAX_CLASSIFY_PATHS: usize = 128;

impl LocalHostEngine {
    pub fn classify_workspace_paths(
        &self,
        project_id: &str,
        paths: Vec<String>,
    ) -> AppResult<Vec<(String, WorkspacePathClass)>> {
        let roots = self.database().root_records(project_id)?;
        let canon_roots: Vec<PathBuf> = roots
            .iter()
            .filter_map(|r| r.absolute_path.canonicalize().ok())
            .collect();
        let mut results = Vec::with_capacity(paths.len().min(MAX_CLASSIFY_PATHS));
        for raw in paths.into_iter().take(MAX_CLASSIFY_PATHS) {
            let class = classify_single_path(&raw, &canon_roots);
            results.push((raw, class));
        }
        Ok(results)
    }
}

fn classify_single_path(raw: &str, canon_roots: &[PathBuf]) -> WorkspacePathClass {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return WorkspacePathClass::Missing;
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        let Ok(canon) = path.canonicalize() else {
            return WorkspacePathClass::Missing;
        };
        if !canon_roots.iter().any(|root| canon.starts_with(root)) {
            return WorkspacePathClass::Missing;
        }
        return meta_class(&canon);
    }
    for root in canon_roots {
        if let Ok(canon) = root.join(path).canonicalize()
            && canon.starts_with(root)
        {
            return meta_class(&canon);
        }
    }
    WorkspacePathClass::Missing
}

fn meta_class(path: &Path) -> WorkspacePathClass {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => WorkspacePathClass::Directory,
        Ok(meta) if meta.is_file() => WorkspacePathClass::File,
        _ => WorkspacePathClass::Missing,
    }
}
