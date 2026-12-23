use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
use sage_editor::{DiskReplace, replace_on_disk};
use sage_workspace::MAX_EDITABLE_BYTES;
use sage_workspace::search::replace::{ReplaceSpec, Replacer, ShownMatches};

use super::{BackendRuntime, DbEditorStore, SearchHit};

const MAX_UNDO_BYTES: usize = 64 * 1024 * 1024;

pub struct ReplacedFile {
    pub resource: ResourceRef,
    pub fingerprint: String,
    pub count: u64,
    pub kept: Vec<SearchHit>,
    before: String,
}

#[derive(Default)]
pub struct ReplaceReport {
    pub replaced: Vec<ReplacedFile>,
    pub skipped: Vec<(ResourceRef, String)>,
}

impl BackendRuntime {
    /// Replaces the chosen matches of each file whose text still has the fingerprint the
    /// search saw. A file that cannot be replaced is skipped with its reason.
    pub fn replace_in_files(
        &self,
        project_id: &str,
        spec: &ReplaceSpec,
        files: Vec<(ShownMatches, String)>,
    ) -> AppResult<ReplaceReport> {
        let replacer = Replacer::new(spec)?;
        let mut report = ReplaceReport::default();
        let mut undo_bytes = 0;
        for (shown, fingerprint) in files {
            let (mut before, mut kept) = (String::new(), Vec::new());
            let written = self.replace_file(project_id, &shown.resource, &fingerprint, |text| {
                if undo_bytes + text.len() > MAX_UNDO_BYTES {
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

    /// Puts back the text of each file that was not changed since it was replaced, and
    /// returns the others with the reason.
    pub fn undo_replace(
        &self,
        project_id: &str,
        files: Vec<ReplacedFile>,
    ) -> Vec<(ResourceRef, String)> {
        let mut skipped = Vec::new();
        for file in files {
            let restored = self.replace_file(project_id, &file.resource, &file.fingerprint, |_| {
                Ok((file.before, file.count))
            });
            if let Err(reason) = restored {
                skipped.push((file.resource, reason));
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
        let store = DbEditorStore(&self.inner.database);
        let written = self
            .workspace_for_root(project_id, &resource.root_id)
            .and_then(|workspace| replace_on_disk(&store, &workspace, resource, fingerprint, edit));
        match written {
            Ok(DiskReplace::Written { fingerprint, count }) => Ok((fingerprint, count)),
            Ok(DiskReplace::Stale | DiskReplace::NoMatches) => {
                Err("it changed in the meantime".into())
            }
            Ok(DiskReplace::KeptUnsaved { .. }) => {
                Err("the new text could not be checked on disk, open the file to look".into())
            }
            Err(AppError::InvalidRequest(reason) | AppError::ResourceLimit(reason)) => Err(reason),
            Err(error) => Err(error.to_string()),
        }
    }
}
