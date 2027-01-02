//! Core chat artifact sync, older-turn scanning, unsaved overlay merging, and core-safe
//! re-exports for `state` and `mermaid` (zero coupling to `AgentRightPane`).

use std::collections::HashSet;

use sage_acp_core::UnsavedArtifact;
use sage_acp_protocol::intent::PageCursor;
use sage_acp_store::{TurnPageCursor, TurnProjection};
use sage_core::artifacts::{ArtifactAnnotation, ArtifactKind};
use sage_domain::repository::FileChange;

pub use crate::agent_shared::artifact_catalog::merge_chat_artifacts;
use crate::agent_shared::artifact_catalog::{
    kind_and_lang, push_edited_file_artifacts, record_to_chat_artifact,
};
pub use crate::agent_shared::artifact_catalog_cache::{
    ArtifactCatalogKey, LoadedDbSummaries, OlderArtifactScanArgs, SharedArtifactCatalog,
    load_db_artifact_summaries, scan_older_page_artifacts_streaming,
};
pub use crate::agent_shared::artifact_drag::ArtifactDragPayload;
pub use crate::agent_shared::artifact_drag::new_artifact_drag_ghost;
use crate::agent_shared::artifact_model::ArtifactOrigin;
pub use crate::artifact_types::{
    ChatArtifact, collect_artifacts_from_turns, plan_markdown, proposed_plan, unsaved_id,
};
use crate::runtime::BackendRuntime;

pub fn scan_older_page_artifacts(
    runtime: &BackendRuntime,
    chat: (&str, &str),
    mut cursor: Option<PageCursor>,
    stop_cursor: Option<&PageCursor>,
    repo_changes: &[FileChange],
    max_pages: usize,
    cap: usize,
) -> (Vec<ChatArtifact>, Option<PageCursor>) {
    let (project_id, chat_id) = chat;
    let mut turns = Vec::new();
    let mut pages = 0usize;
    while let Some(next) = cursor.take()
        && pages < max_pages
    {
        if stop_cursor.is_some_and(|stop| stop.as_str() == next.as_str()) {
            cursor = Some(next);
            break;
        }
        let Ok(page_cursor) = TurnPageCursor::new("cursor", next.as_str()) else {
            break;
        };
        let Ok(page) = runtime.load_chat_page_with_cursor(project_id, chat_id, Some(page_cursor))
        else {
            break;
        };
        if page.turns.as_slice().is_empty() {
            break;
        }
        turns.extend(page.turns.as_slice().iter().cloned());
        cursor = page.next_cursor;
        pages += 1;
    }
    (
        extract_older_turn_artifacts(&turns, repo_changes, cap),
        cursor,
    )
}

pub fn load_db_artifacts_and_annotations(
    runtime: &BackendRuntime,
    project_id: &str,
    chat_id: &str,
) -> Option<(Vec<ChatArtifact>, Vec<ArtifactAnnotation>)> {
    let summaries = runtime.list_chat_artifacts(project_id, chat_id).ok()?;
    let mut artifacts = Vec::with_capacity(summaries.len());
    let mut seen_ids = HashSet::with_capacity(summaries.len());
    let mut annotations: Vec<ArtifactAnnotation> = Vec::new();
    for summary in summaries {
        if seen_ids.insert(summary.id.clone())
            && let Ok(record) =
                runtime.read_artifact_with_versions(project_id, chat_id, &summary.id, None)
        {
            artifacts.push(record_to_chat_artifact(&record));
            annotations.extend(record.annotations);
        }
    }
    Some((artifacts, annotations))
}

pub fn extract_older_turn_artifacts(
    turns: &[TurnProjection],
    repo_changes: &[FileChange],
    cap: usize,
) -> Vec<ChatArtifact> {
    if turns.is_empty() || cap == 0 {
        return Vec::new();
    }
    let mut out = collect_artifacts_from_turns(turns);
    let mut seen: HashSet<String> = out.iter().map(|a| a.id.clone()).collect();
    push_edited_file_artifacts(turns, repo_changes, &mut seen, &mut out, cap);
    out.truncate(cap);
    out
}

pub fn show_unsaved(
    catalog: &mut Vec<ChatArtifact>,
    unsaved: &[UnsavedArtifact],
    keeps_saved: impl Fn(&str) -> bool,
) {
    for artifact in unsaved {
        let id = unsaved_id(artifact);
        let origin = ArtifactOrigin::Writing {
            is_patch: artifact.is_patch,
        };
        let saved = catalog.iter_mut().find(|saved| saved.id == id);
        if let Some(saved) = saved {
            if !keeps_saved(&id) {
                if let Some(title) = &artifact.title {
                    saved.title.clone_from(title);
                }
                saved.markdown.clone_from(&artifact.content);
                if !matches!(saved.origin, ArtifactOrigin::Writing { .. }) {
                    let next = saved.version_count.max(saved.version).saturating_add(1);
                    saved.version = next;
                    saved.version_count = next;
                }
                saved.origin = origin.clone();
            }
            continue;
        }
        let kind = artifact.kind.unwrap_or(ArtifactKind::Markdown);
        let (kind, lang) = kind_and_lang(kind, artifact.language.as_deref());
        let title = artifact.title.clone();
        let new = ChatArtifact {
            id,
            title: title.unwrap_or_else(|| "New artifact".to_owned()),
            kind,
            lang: lang.to_owned(),
            markdown: artifact.content.clone(),
            version: 1,
            version_count: 1,
            summary: artifact.title.clone(),
            from_db: false,
            origin,
            origin_turn: None,
            origin_anchor: None,
            has_explicit_title: artifact.title.is_some(),
            history: Vec::new(),
        };
        catalog.insert(0, new);
    }
}
