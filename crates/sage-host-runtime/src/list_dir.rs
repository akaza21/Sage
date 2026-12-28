//! Bounded single and batched Explorer directory listing for `LocalHostEngine`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sage_core::error::{AppError, AppResult};
use sage_domain::project::DirectoryListing;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::rpc::HostRpcError;
use sage_workbench_store::{EditorValue, ProjectRegistryStore};
use sage_workspace::ignore_rules::{IgnoreRules, global_excludes_path};
use sage_workspace::path_glob::{PathGlobs, default_files_exclude};
use sage_workspace::{ListDirectoryOptions, Workspace};

use crate::local_engine::LocalHostEngine;
use crate::remote_dirs::ALL_DRIVES;
use crate::workspace_ops::MAX_EXPLORER_ENTRIES;

pub(crate) fn expand_remote_path(raw: &str) -> Result<PathBuf, HostRpcError> {
    let trimmed = raw.trim();
    if trimmed == "~" {
        std::env::home_dir().ok_or_else(|| HostRpcError::NotFound {
            message: "Could not determine the home folder on the remote computer.".into(),
        })
    } else if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        Ok(std::env::home_dir()
            .ok_or_else(|| HostRpcError::NotFound {
                message: "Could not determine the home folder on the remote computer.".into(),
            })?
            .join(rest))
    } else if cfg!(windows) && trimmed == ALL_DRIVES {
        Err(HostRpcError::InvalidRequest {
            message: "Choose a drive first.".into(),
        })
    } else if cfg!(windows) && trimmed.len() == 2 && trimmed.ends_with(':') {
        Ok(PathBuf::from(format!("{trimmed}\\")))
    } else {
        Ok(PathBuf::from(trimmed))
    }
}

pub type DirListOutcome = Result<DirectoryListing, (String, bool)>;

struct PreparedRoot {
    workspace: Workspace,
    rules: IgnoreRules,
}

pub fn dir_list_error(err: AppError) -> (String, bool) {
    let not_found = matches!(
        &err,
        AppError::Io(io) if io.kind() == std::io::ErrorKind::NotFound
    );
    (err.public_message(), not_found)
}

impl LocalHostEngine {
    pub fn list_directory(
        &self,
        project_id: &str,
        root_id: &str,
        relative_path: &str,
    ) -> AppResult<DirectoryListing> {
        let settings = self.settings().editor_settings_in(project_id)?;
        let hide_ignored =
            settings.get("explorer.showIgnored") == Some(&EditorValue::Text("hidden"));
        let files_exclude = match settings.get("files.exclude") {
            Some(EditorValue::Globs(patterns)) => patterns.clone(),
            _ => default_files_exclude(),
        };
        let excluded = PathGlobs::new(&files_exclude);
        let workspace = self.workspace_for_root(project_id, root_id)?;
        workspace.list_directory_with_options(
            &ResourceRef {
                root_id: root_id.to_owned(),
                relative_path: relative_path.to_owned(),
            },
            ListDirectoryOptions {
                max_entries: Some(MAX_EXPLORER_ENTRIES),
                include_byte_len: false,
                hide_ignored,
                excluded: Some(&excluded),
                skip_root_target: true,
                ignore_rules: None,
            },
        )
    }

    /// Lists `dirs` in one batch, loading project roots, SQLite settings, ignore rules,
    /// and compiled exclude globs at most once for the whole Explorer refresh.
    pub fn list_directories(
        &self,
        project_id: &str,
        dirs: &[(String, String)],
    ) -> Vec<((String, String), DirListOutcome)> {
        if dirs.is_empty() {
            return Vec::new();
        }
        let settings = match self.settings().editor_settings_in(project_id) {
            Ok(settings) => settings,
            Err(err) => {
                let err = dir_list_error(err);
                return dirs
                    .iter()
                    .map(|dir| (dir.clone(), Err(err.clone())))
                    .collect();
            }
        };
        let hide_ignored =
            settings.get("explorer.showIgnored") == Some(&EditorValue::Text("hidden"));
        let files_exclude = match settings.get("files.exclude") {
            Some(EditorValue::Globs(patterns)) => patterns.clone(),
            _ => default_files_exclude(),
        };
        let excluded = PathGlobs::new(&files_exclude);
        let roots = match self.database().root_records(project_id) {
            Ok(roots) => roots,
            Err(err) => {
                let err = dir_list_error(err);
                return dirs
                    .iter()
                    .map(|dir| (dir.clone(), Err(err.clone())))
                    .collect();
            }
        };
        let global_excludes = global_excludes_path();
        let mut root_cache: HashMap<String, Result<PreparedRoot, (String, bool)>> = HashMap::new();
        dirs.iter()
            .map(|(root_id, relative_path)| {
                let prepared = root_cache.entry(root_id.clone()).or_insert_with(|| {
                    let Some(record) = roots.iter().find(|r| &r.id == root_id) else {
                        return Err((
                            AppError::InvalidRequest("root does not belong to project".into())
                                .public_message(),
                            false,
                        ));
                    };
                    let workspace =
                        Workspace::open(project_id, &record.id, Path::new(&record.absolute_path))
                            .map_err(dir_list_error)?;
                    let rules =
                        IgnoreRules::load(workspace.root(), true, global_excludes.as_deref());
                    Ok(PreparedRoot { workspace, rules })
                });
                let res = match prepared {
                    Ok(prepared) => prepared
                        .workspace
                        .list_directory_with_options(
                            &ResourceRef {
                                root_id: root_id.clone(),
                                relative_path: relative_path.clone(),
                            },
                            ListDirectoryOptions {
                                max_entries: Some(MAX_EXPLORER_ENTRIES),
                                include_byte_len: false,
                                hide_ignored,
                                excluded: Some(&excluded),
                                skip_root_target: true,
                                ignore_rules: Some(&prepared.rules),
                            },
                        )
                        .map_err(dir_list_error),
                    Err(err) => Err(err.clone()),
                };
                ((root_id.clone(), relative_path.clone()), res)
            })
            .collect()
    }
}
