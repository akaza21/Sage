//! Shared, `Arc`-backed merged `ArtifactCatalog` cache and zero-body DB summary loaders (`#1386`-`#1388`).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::{AcpChatPage, TurnPageCursor};
use sage_domain::repository::FileChange;
use sage_host_protocol::id::HostId;

use crate::artifact_types::{ChatArtifact, collect_artifacts_from_turns};
use crate::runtime::BackendRuntime;
use crate::state::LoadedChat;

use super::artifact_catalog::{
    merge_chat_artifacts_shared, push_edited_file_artifacts, summary_to_chat_artifact,
};

pub type LoadedDbSummaries = (
    Arc<[Arc<ChatArtifact>]>,
    HashMap<String, String>,
    usize,
    usize,
);

/// Zero-body metadata-only loader for Overview and Explorer (`#1386`, 0 `read_artifact_with_versions` calls).
pub fn load_db_artifact_summaries(
    runtime: &BackendRuntime,
    host_id: HostId,
    project_id: &str,
    chat_id: &str,
) -> Option<LoadedDbSummaries> {
    let summaries = runtime
        .list_chat_artifacts_for_host(host_id, project_id, chat_id)
        .ok()?;
    let digests = runtime
        .list_chat_artifact_content_digests_for_host(host_id, project_id, chat_id)
        .unwrap_or_default();
    let mut artifacts = Vec::with_capacity(summaries.len());
    let mut seen_ids = HashSet::with_capacity(summaries.len());
    let mut unresolved_total = 0usize;
    for summary in summaries {
        if seen_ids.insert(summary.id.clone()) {
            unresolved_total = unresolved_total.saturating_add(summary.unresolved_annotation_count);
            let digest = digests.get(&summary.id).cloned();
            artifacts.push(Arc::new(summary_to_chat_artifact(&summary, digest)));
        }
    }
    let total_count = artifacts.len();
    Some((Arc::from(artifacts), digests, total_count, unresolved_total))
}

pub struct OlderArtifactScanArgs<'a> {
    pub host_id: HostId,
    pub project_id: &'a str,
    pub chat_id: &'a str,
    pub cursor: Option<PageCursor>,
    pub stop_cursor: Option<&'a PageCursor>,
    pub repo_changes: &'a [FileChange],
    pub max_pages: usize,
    pub cap: usize,
    pub cancel: &'a AtomicBool,
}

/// Page-streaming, cancellable, cursor-preserving older-artifact discovery (`#1387`).
///
/// Retains at most 1 page of turns in memory at a time and preserves the continuation cursor
/// whenever stopped by `max_pages`, `cap`, `stop_cursor`, cancellation, or transient read error.
pub fn scan_older_page_artifacts_streaming(
    runtime: &BackendRuntime,
    args: OlderArtifactScanArgs<'_>,
) -> (Vec<ChatArtifact>, Option<PageCursor>, bool) {
    let OlderArtifactScanArgs {
        host_id,
        project_id,
        chat_id,
        mut cursor,
        stop_cursor,
        repo_changes,
        max_pages,
        cap,
        cancel,
    } = args;
    let mut out: Vec<ChatArtifact> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut pages = 0usize;
    while let Some(next) = cursor.take() {
        if cancel.load(Ordering::Acquire) {
            return (out, Some(next), true);
        }
        if pages >= max_pages || out.len() >= cap {
            cursor = Some(next);
            break;
        }
        if stop_cursor.is_some_and(|stop| stop.as_str() == next.as_str()) {
            cursor = Some(next);
            break;
        }
        let Ok(page_cursor) = TurnPageCursor::new("cursor", next.as_str()) else {
            break;
        };
        let Ok(page) = runtime.load_chat_page_with_cursor_for_host_cancellable(
            host_id,
            project_id,
            chat_id,
            Some(page_cursor),
            cancel,
        ) else {
            if cancel.load(Ordering::Acquire) {
                return (out, Some(next), true);
            }
            cursor = Some(next);
            break;
        };
        if cancel.load(Ordering::Acquire) {
            return (out, Some(next), true);
        }
        let page_turns = page.turns.as_slice();
        if page_turns.is_empty() {
            cursor = None;
            break;
        }
        for art in collect_artifacts_from_turns(page_turns) {
            if out.len() >= cap {
                break;
            }
            if seen.insert(art.id.clone()) {
                out.push(art);
            }
        }
        push_edited_file_artifacts(page_turns, repo_changes, &mut seen, &mut out, cap);
        cursor = page.next_cursor;
        pages += 1;
        if out.len() >= cap {
            break;
        }
    }
    (out, cursor, false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactCatalogKey {
    pub host_id: HostId,
    pub project_id: Option<String>,
    pub chat_id: Option<String>,
    pub artifacts_revision: u64,
    pub git_revision: u64,
    pub older_revision: u64,
    pub unsaved_revision: u64,
    pub repo_changes_sig: u64,
    pub db_items_ptr: usize,
    pub db_items_len: usize,
    pub page_turns_len: usize,
    pub page_projection_revision: u64,
}

/// Cached immutable `Arc<[Arc<ChatArtifact>]>` catalog snapshot shared across Overview,
/// Explorer, and RightPane without cloning full bodies or re-merging on unchanged frames (`#1388`).
pub struct SharedArtifactCatalog {
    key: ArtifactCatalogKey,
    page_ref: Option<Weak<AcpChatPage>>,
    items: Arc<[Arc<ChatArtifact>]>,
    build_count: u64,
}

impl SharedArtifactCatalog {
    pub fn matches(&self, key: &ArtifactCatalogKey, loaded: Option<&LoadedChat>) -> bool {
        if self.key != *key {
            return false;
        }
        match (&self.page_ref, loaded) {
            (None, None) => true,
            (Some(weak), Some(chat)) => weak
                .upgrade()
                .is_some_and(|cached| Arc::ptr_eq(&cached, &chat.page)),
            _ => false,
        }
    }

    pub fn items(&self) -> Arc<[Arc<ChatArtifact>]> {
        Arc::clone(&self.items)
    }

    pub fn build_count(&self) -> u64 {
        self.build_count
    }

    pub fn get_or_build(
        slot: &RefCell<Option<Self>>,
        key: ArtifactCatalogKey,
        db: &[Arc<ChatArtifact>],
        loaded: Option<&LoadedChat>,
        repo_changes: &[FileChange],
        older_artifacts: &[Arc<ChatArtifact>],
    ) -> Arc<[Arc<ChatArtifact>]> {
        {
            let guard = slot.borrow();
            if let Some(cached) = guard.as_ref()
                && cached.matches(&key, loaded)
            {
                return Arc::clone(&cached.items);
            }
        }
        let merged = merge_chat_artifacts_shared(db, loaded, repo_changes, older_artifacts);
        let prev_builds = slot.borrow().as_ref().map_or(0, |c| c.build_count);
        let next = Self {
            key,
            page_ref: loaded.map(|l| Arc::downgrade(&l.page)),
            items: Arc::clone(&merged),
            build_count: prev_builds.saturating_add(1),
        };
        *slot.borrow_mut() = Some(next);
        merged
    }
}
