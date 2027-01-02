//! Pure-leaf Agent right-pane `PreparedPatch` loader and async projection slot (`#1433`).

use std::sync::Arc;

use gpui::Task;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;

use sage_gpui_core::diff::diff_patch::{PreparedPatch, load_or_prepare_patch};
use sage_gpui_core::runtime::{
    BackendRuntime, ChatTurn, DiffCacheKey, DiffCacheScope, DiffVersionStamp,
};

#[derive(Default)]
pub(super) struct DiffPrepareSlot {
    pub(super) generation: u64,
    pub(super) target_split: Option<bool>,
    pub(super) task: Option<Task<()>>,
}

impl DiffPrepareSlot {
    pub(super) fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.target_split = None;
        self.task = None;
    }
}

fn lookup_hunk_or_whole_patch(
    runtime: &BackendRuntime,
    key: &DiffCacheKey,
) -> Option<Arc<PreparedPatch>> {
    let cache = runtime.shared_diff_cache();
    if let Some(hit) = cache.get::<PreparedPatch>(key) {
        return Some(hit);
    }
    if !key.whole_file {
        let whole_key = DiffCacheKey {
            whole_file: true,
            ..key.clone()
        };
        if let Some(hit) = cache.get::<PreparedPatch>(&whole_key) {
            return Some(hit);
        }
    }
    None
}

pub(super) fn load_agent_patch(
    runtime: &BackendRuntime,
    pid: &str,
    resource: &ResourceRef,
    git_scope: Option<GitDiffScope>,
    revisions: (u64, u64),
    chat: Option<&ChatTurn>,
) -> Result<Arc<PreparedPatch>, String> {
    let host = runtime.host_for_project(pid);
    let make_key = |scope: Option<&GitDiffScope>, chat_scope: Option<ChatTurn>| DiffCacheKey {
        host,
        project_id: pid.to_owned(),
        resource: resource.clone(),
        scope: DiffCacheScope::from_git(scope),
        whole_file: false,
        version: DiffVersionStamp {
            git_revision: revisions.0,
            editor_save_revision: revisions.1,
            chat_scope,
        },
    };
    match chat {
        None => {
            let key = make_key(git_scope.as_ref(), None);
            load_or_prepare_patch(runtime, key, || {
                runtime.git_scoped_file_diff(pid, resource, git_scope)
            })
            .map_err(|err| err.public_message())
        }
        Some(chat) => {
            let chat_key = make_key(None, Some(chat.clone()));
            if let Some(hit) = lookup_hunk_or_whole_patch(runtime, &chat_key) {
                return Ok(hit);
            }
            let git_key = make_key(None, None);
            let cached_git = lookup_hunk_or_whole_patch(runtime, &git_key);
            let git_res = match &cached_git {
                Some(hit) => Ok(hit.file_diff().clone()),
                None => runtime.git_file_diff(pid, resource),
            };
            let (diff, is_saved) = runtime.chat_diff(pid, chat, resource, git_res);
            match (diff, is_saved, cached_git) {
                (Ok(_), false, Some(hit)) => Ok(hit),
                (Ok(diff), true, _) => {
                    let built = PreparedPatch::from_file_diff(diff);
                    runtime.shared_diff_cache().insert(
                        chat_key,
                        Arc::clone(&built),
                        built.byte_size(),
                    );
                    Ok(built)
                }
                (Ok(diff), false, None) => {
                    let built = PreparedPatch::from_file_diff(diff);
                    runtime.shared_diff_cache().insert(
                        git_key,
                        Arc::clone(&built),
                        built.byte_size(),
                    );
                    Ok(built)
                }
                (Err(err), _, _) => Err(err.public_message()),
            }
        }
    }
}
