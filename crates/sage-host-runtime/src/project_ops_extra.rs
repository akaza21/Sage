//! Bounded workspace path classification helpers for `LocalHostEngine`.

use std::path::{Component, Path, PathBuf};

use sage_core::error::AppResult;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::rpc::{ClassifiedWorkspacePath, WorkspacePathClass};
use sage_workbench_store::ProjectRegistryStore;

use crate::local_engine::LocalHostEngine;

const MAX_CLASSIFY_PATHS: usize = 128;

impl LocalHostEngine {
    pub fn classify_workspace_paths(
        &self,
        project_id: &str,
        paths: Vec<String>,
    ) -> AppResult<Vec<ClassifiedWorkspacePath>> {
        let roots = self.database().root_records(project_id)?;
        let canon_roots: Vec<(String, PathBuf)> = roots
            .iter()
            .filter_map(|r| Some((r.id.clone(), r.absolute_path.canonicalize().ok()?)))
            .collect();
        let mut results = Vec::with_capacity(paths.len().min(MAX_CLASSIFY_PATHS));
        for raw in paths.into_iter().take(MAX_CLASSIFY_PATHS) {
            let (class, resource) = classify_single_path(&raw, &canon_roots);
            results.push(ClassifiedWorkspacePath {
                raw,
                class,
                resource,
            });
        }
        Ok(results)
    }
}

fn classify_single_path(
    raw: &str,
    canon_roots: &[(String, PathBuf)],
) -> (WorkspacePathClass, Option<ResourceRef>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return (WorkspacePathClass::Missing, None);
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        let Ok(canon) = path.canonicalize() else {
            return (WorkspacePathClass::Missing, None);
        };
        let Some((root_id, root)) = canon_roots
            .iter()
            .filter(|(_, root)| canon.starts_with(root))
            .max_by_key(|(_, root)| root.components().count())
        else {
            return (WorkspacePathClass::Missing, None);
        };
        return classified_match(&canon, root_id, root);
    }
    for (root_id, root) in canon_roots {
        if let Ok(canon) = root.join(path).canonicalize()
            && canon.starts_with(root)
        {
            let matched = classified_match(&canon, root_id, root);
            if matched.0 != WorkspacePathClass::Missing {
                return matched;
            }
        }
    }
    (WorkspacePathClass::Missing, None)
}

fn classified_match(
    canon: &Path,
    root_id: &str,
    root: &Path,
) -> (WorkspacePathClass, Option<ResourceRef>) {
    let class = meta_class(canon);
    if class == WorkspacePathClass::Missing {
        return (WorkspacePathClass::Missing, None);
    }
    let resource = canonical_relative_path(canon, root).map(|relative_path| ResourceRef {
        root_id: root_id.to_owned(),
        relative_path,
    });
    (class, resource)
}

fn canonical_relative_path(canon: &Path, root: &Path) -> Option<String> {
    let rel = canon.strip_prefix(root).ok()?;
    let parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    Some(parts.join("/"))
}

fn meta_class(path: &Path) -> WorkspacePathClass {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => WorkspacePathClass::Directory,
        Ok(meta) if meta.is_file() => WorkspacePathClass::File,
        _ => WorkspacePathClass::Missing,
    }
}
