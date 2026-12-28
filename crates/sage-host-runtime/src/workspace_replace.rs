//! Replacing text in many files, and undoing it.

use std::sync::atomic::{AtomicBool, Ordering};

use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
use sage_editor::{DiskReplace, replace_on_disk};
use sage_workspace::MAX_EDITABLE_BYTES;
use sage_workspace::search::replace::{ReplaceSpec, Replacer, ShownMatches};

use crate::engine_dto_types::SearchHit;
use crate::local_engine::LocalHostEngine;
use crate::workspace_ops::DbEditorStore;

pub const CHANGED_SINCE_READ: &str = "it changed in the meantime";
pub const MAX_UNDO_BYTES: usize = 64 * 1024 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct ReplacedFile {
    pub resource: ResourceRef,
    pub fingerprint: String,
    pub count: u64,
    pub kept: Vec<SearchHit>,
    before: String,
}

impl ReplacedFile {
    pub const fn undo_bytes(&self) -> usize {
        self.before.len()
    }
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct ReplaceReport {
    pub replaced: Vec<ReplacedFile>,
    pub skipped: Vec<(ResourceRef, String)>,
    pub cancelled: bool,
}

impl LocalHostEngine {
    pub fn replace_in_files(
        &self,
        project_id: &str,
        spec: &ReplaceSpec,
        files: Vec<(ShownMatches, String)>,
        undo_room: usize,
        cancel: &AtomicBool,
    ) -> AppResult<ReplaceReport> {
        let undo_room = undo_room.min(MAX_UNDO_BYTES);
        let replacer = Replacer::new(spec)?;
        let mut report = ReplaceReport::default();
        let mut undo_bytes = 0;
        for (shown, fingerprint) in files {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            let (mut before, mut kept) = (String::new(), Vec::new());
            let written = self.replace_file(project_id, &shown.resource, &fingerprint, |text| {
                if undo_bytes + text.len() > undo_room {
                    return Err(AppError::ResourceLimit(
                        "Undo holds no more text, replace again for the rest".into(),
                    ));
                }
                let replaced = replacer.replace(text, Some(&shown), MAX_EDITABLE_BYTES as usize)?;
                text.clone_into(&mut before);
                kept = replaced.kept;
                Ok((replaced.content, replaced.count))
            });
            match written {
                Ok((fingerprint, count)) => {
                    undo_bytes += before.len();
                    for hit in &mut kept {
                        hit.fingerprint.clone_from(&fingerprint);
                    }
                    report.replaced.push(ReplacedFile {
                        resource: shown.resource,
                        fingerprint,
                        count,
                        kept,
                        before,
                    });
                }
                Err(reason) => report.skipped.push((shown.resource, reason)),
            }
        }
        Ok(self.after_workspace_edit(project_id, report))
    }

    pub fn undo_replace(
        &self,
        project_id: &str,
        files: Vec<ReplacedFile>,
    ) -> Vec<(ReplacedFile, String)> {
        let mut skipped = Vec::new();
        for file in files {
            let restored = self.replace_file(project_id, &file.resource, &file.fingerprint, |_| {
                Ok((file.before.clone(), file.count))
            });
            if let Err(reason) = restored {
                skipped.push((file, reason));
            }
        }
        self.after_workspace_edit(project_id, skipped)
    }

    fn replace_file(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        fingerprint: &str,
        edit: impl FnOnce(&str) -> AppResult<(String, u64)>,
    ) -> Result<(String, u64), String> {
        let _turn = self.one_save_or_move();
        let store = DbEditorStore(self.database());
        let written = self
            .workspace_for_root(project_id, &resource.root_id)
            .and_then(|workspace| replace_on_disk(&store, &workspace, resource, fingerprint, edit));
        match written {
            Ok(DiskReplace::Written { fingerprint, count }) => Ok((fingerprint, count)),
            Ok(DiskReplace::Stale | DiskReplace::NoMatches) => Err(CHANGED_SINCE_READ.into()),
            Ok(DiskReplace::KeptUnsaved { .. }) => {
                Err("the new text could not be checked on disk, open the file to look".into())
            }
            Err(AppError::InvalidRequest(reason) | AppError::ResourceLimit(reason)) => Err(reason),
            Err(error) => Err(error.public_message().trim_end_matches('.').to_owned()),
        }
    }
}
