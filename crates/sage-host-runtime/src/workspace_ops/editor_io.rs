//! Checked direct saves, verified range saves, conditional opens, and
//! clean-stat / chunked-transfer engine helpers (`#1399`, `#1400`, `#1401`, `#1402`).

use std::path::PathBuf;
use std::time::Duration;

use sage_core::error::AppResult;
use sage_domain::editor::{BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion};
use sage_domain::resource::ResourceRef;
use sage_editor::{
    ConditionalOpen, DirectSaveOutcome, RangeSaveOutcome, RangeSaveRequest, SaveFormatOptions,
    open_document_if_changed, open_untitled, save_direct_checked_with_stat,
    save_ranges_direct_with_stat, version_to_replace,
};

use super::DbEditorStore;
use crate::editor_open_cache::{CleanStatRecord, OwnedTrustedHint};
use crate::local_engine::LocalHostEngine;

impl LocalHostEngine {
    /// Opens a document conditionally against an optional known disk version (`#1402`).
    /// Supplies a watched clean-stat hint when safe, falling back to single-open content
    /// hashing otherwise so unchanged replies transfer zero body bytes.
    pub fn open_editor_document_conditional(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        known_version: Option<&DocumentVersion>,
    ) -> AppResult<ConditionalOpen> {
        let store = DbEditorStore(self.database());
        if resource.is_untitled() {
            let doc = open_untitled(&store, project_id, resource)?;
            return Ok(ConditionalOpen::Changed {
                document: Box::new(doc),
                stat: None,
            });
        }
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let trusted_owned = known_version.and_then(|known| {
            self.inner.editor_open_cache.lookup_trusted(
                self.repo_state(),
                project_id,
                resource,
                workspace.root(),
                known,
            )
        });
        let outcome = open_document_if_changed(
            &store,
            &workspace,
            resource,
            known_version,
            trusted_owned.as_ref().map(OwnedTrustedHint::as_hint),
        )?;
        match &outcome {
            ConditionalOpen::Unchanged {
                disk,
                line_ending,
                encoding,
                stat,
            } => {
                self.inner.editor_open_cache.record_clean(
                    self.repo_state(),
                    CleanStatRecord {
                        project_id,
                        resource,
                        workspace_root: workspace.root(),
                        stat: *stat,
                        version: disk.clone(),
                        line_ending: line_ending.clone(),
                        encoding: *encoding,
                    },
                );
            }
            ConditionalOpen::Changed { document, stat } => {
                if !document.dirty
                    && document.conflict.is_none()
                    && let Some(stat) = *stat
                {
                    self.inner.editor_open_cache.record_clean(
                        self.repo_state(),
                        CleanStatRecord {
                            project_id,
                            resource: &document.resource,
                            workspace_root: workspace.root(),
                            stat,
                            version: document.disk.clone(),
                            line_ending: document.line_ending.clone(),
                            encoding: document.encoding,
                        },
                    );
                } else {
                    self.inner
                        .editor_open_cache
                        .invalidate_resource(project_id, resource);
                }
            }
            ConditionalOpen::Deleted => {
                self.inner
                    .editor_open_cache
                    .invalidate_resource(project_id, resource);
            }
        }
        Ok(outcome)
    }

    /// Saves an editor document directly to disk while reporting whether formatting
    /// or line-ending canonicalization transformed the submitted text (`#1399`).
    pub fn save_editor_document_checked(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
        as_typed: bool,
    ) -> AppResult<DirectSaveOutcome> {
        let format = if as_typed {
            SaveFormatOptions::default()
        } else {
            self.save_format(project_id)?
        };
        let _turn = self.one_save_or_move();
        let resource = request.resource.clone();
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let store = DbEditorStore(self.database());
        let outcome = save_direct_checked_with_stat(&store, &workspace, request, format)?;
        self.update_open_cache_after_save(project_id, &resource, workspace.root(), &outcome);
        if outcome.result.outcome == "saved" {
            self.after_workspace_edit(project_id, ());
        }
        Ok(outcome)
    }

    /// Checked Save As used by chunked editor transfers (`#1401`).
    pub fn save_editor_text_as_checked(
        &self,
        project_id: &str,
        request: BufferRebaseRequest,
        as_typed: bool,
    ) -> AppResult<DirectSaveOutcome> {
        let file = request.resource.clone();
        let workspace = self.workspace_for_root(project_id, &file.root_id)?;
        let expected_disk = version_to_replace(&workspace, &file)?;
        let saved = self.save_editor_document_checked(
            project_id,
            BufferSnapshotRequest {
                resource: request.resource,
                base: expected_disk,
                line_ending: request.line_ending,
                encoding: request.encoding,
                content: request.content,
                revision: request.revision,
            },
            as_typed,
        );
        if !matches!(&saved, Ok(outcome) if outcome.result.outcome != "conflict") {
            self.discard_unsaved_text(project_id, &file)?;
        }
        saved
    }

    /// Applies bounded, verified range edits directly against the current disk base (`#1400`).
    pub fn save_editor_ranges_checked(
        &self,
        project_id: &str,
        mut request: RangeSaveRequest,
        as_typed: bool,
    ) -> AppResult<RangeSaveOutcome> {
        request.format = if as_typed {
            SaveFormatOptions::default()
        } else {
            self.save_format(project_id)?
        };
        let _turn = self.one_save_or_move();
        let resource = request.resource.clone();
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let store = DbEditorStore(self.database());
        let outcome = save_ranges_direct_with_stat(&store, &workspace, request)?;
        match &outcome {
            RangeSaveOutcome::Saved(saved) => {
                self.update_open_cache_after_save(project_id, &resource, workspace.root(), saved);
                if saved.result.outcome == "saved" {
                    self.after_workspace_edit(project_id, ());
                }
            }
            RangeSaveOutcome::BaseConflict { .. } => {
                self.inner
                    .editor_open_cache
                    .invalidate_resource(project_id, &resource);
            }
            RangeSaveOutcome::Fallback(_) => {}
        }
        Ok(outcome)
    }

    /// Configures the inactivity TTL for chunked editor transfers (`#1401`).
    pub fn set_editor_transfer_ttl(&self, ttl: Duration) {
        self.inner.editor_transfers.set_ttl(ttl);
    }

    /// Returns the number of live chunked editor transfers after pruning expired ones.
    pub fn active_editor_transfer_count(&self) -> usize {
        self.inner.editor_transfers.active_count()
    }

    /// Returns the private staging directory used for spilled chunked editor transfers.
    pub fn editor_transfer_staging_dir(&self) -> PathBuf {
        self.inner.editor_transfers.staging_dir()
    }

    /// Returns `(trusted_hits, invalidations, cached_entries)` for the watched open cache (`#1402`).
    pub fn editor_open_cache_stats(&self) -> (u64, u64, usize) {
        self.inner.editor_open_cache.stats()
    }

    pub(super) fn update_open_cache_after_save(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        workspace_root: &std::path::Path,
        outcome: &DirectSaveOutcome,
    ) {
        if matches!(outcome.result.outcome.as_str(), "saved" | "unchanged")
            && !outcome.result.document.dirty
            && outcome.result.document.conflict.is_none()
            && let Some(stat) = outcome.stat
        {
            self.inner.editor_open_cache.record_clean(
                self.repo_state(),
                CleanStatRecord {
                    project_id,
                    resource: &outcome.result.document.resource,
                    workspace_root,
                    stat,
                    version: outcome.result.document.disk.clone(),
                    line_ending: outcome.result.document.line_ending.clone(),
                    encoding: outcome.result.document.encoding,
                },
            );
        } else {
            self.inner
                .editor_open_cache
                .invalidate_resource(project_id, resource);
        }
    }
}
