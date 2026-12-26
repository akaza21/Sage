use std::fmt;
use std::io::Read as _;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use gpui::{App, Entity, EntityId, Task};
use gpui_component::Rope;
use lsp_types::ShowDocumentParams;
use sage_domain::editor::TextEncoding;
use sage_domain::resource::ResourceRef;
use sage_lsp::{LSP_MAX_FILE_BYTES, canonical_uri_key, uri_to_path};

pub(in crate::editor) struct MovedFile {
    pub(in crate::editor) project_id: String,
    pub(in crate::editor) from: ResourceRef,
    pub(in crate::editor) to: ResourceRef,
}

pub(in crate::editor) enum DocumentEvent {
    Edited {
        source_view: EntityId,
        revision: u64,
    },
    GutterChanged,
    SavedAs(MovedFile),
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FileChange {
    Indent { size: usize, spaces: bool },
    LineEnding(&'static str),
    Encoding(TextEncoding),
    Language(&'static str),
}

#[derive(Default)]
pub(in crate::editor) struct ChosenForFile {
    pub(in crate::editor) indent: Option<(usize, bool)>,
    pub(in crate::editor) language: Option<&'static str>,
    pub(in crate::editor) revision: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::editor) enum SaveReason {
    Auto,
    Asked,
    Closing,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(in crate::editor) struct DocumentRope(pub(in crate::editor) Rope);

impl DocumentRope {
    pub(in crate::editor) fn contains(&self, ch: char) -> bool {
        self.0.chunks().any(|chunk| chunk.contains(ch))
    }
}

impl Deref for DocumentRope {
    type Target = Rope;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for DocumentRope {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl fmt::Display for DocumentRope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0.chunks() {
            f.write_str(chunk)?;
        }
        Ok(())
    }
}

#[derive(Default)]
pub(in crate::editor) struct UnsavedCopy {
    pub(in crate::editor) latest_revision: Arc<AtomicU64>,
    pub(in crate::editor) waiting_since: Option<Instant>,
    pub(in crate::editor) task: Option<Task<()>>,
    pub(in crate::editor) exists: bool,
    pub(in crate::editor) told_failure: Option<String>,
}

impl UnsavedCopy {
    pub(in crate::editor) fn loaded(&mut self, revision: u64, exists: bool) {
        self.latest_revision.fetch_max(revision, Ordering::AcqRel);
        self.exists = exists;
    }

    pub(in crate::editor) fn next_revision(&mut self) -> u64 {
        self.task = None;
        self.waiting_since = None;
        self.latest_revision.fetch_add(1, Ordering::AcqRel) + 1
    }
}

use crate::runtime::resolve_problem_resource;
use crate::state::WorkbenchState;

pub(crate) const EXTERNAL_DEF_ROOT_ID: &str = "__sage_external_def__";

pub(crate) fn is_external_definition_resource(res: &ResourceRef) -> bool {
    res.root_id == EXTERNAL_DEF_ROOT_ID
}

pub(crate) fn is_library_definition_path(path: &Path) -> bool {
    path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        s.eq_ignore_ascii_case("node_modules")
            || s.eq_ignore_ascii_case(".cargo")
            || s.eq_ignore_ascii_case(".rustup")
            || s.eq_ignore_ascii_case(".venv")
            || s.eq_ignore_ascii_case("site-packages")
    })
}

pub(crate) fn open_definition_target(
    state: &Entity<WorkbenchState>,
    cur_key: &str,
    p: &ShowDocumentParams,
    cx: &mut App,
) -> bool {
    if p.external == Some(true)
        || matches!(p.uri.scheme().map(|s| s.as_str()), Some("http" | "https"))
        || canonical_uri_key(&p.uri) == cur_key
    {
        return false;
    }
    let Ok(path) = uri_to_path(&p.uri) else {
        return false;
    };
    let line = p.selection.map(|r| r.start.line as usize + 1);
    state.update(cx, |st, cx| {
        let Some(pid) = st.active_project.as_ref().map(|pr| pr.id.clone()) else {
            return;
        };
        let roots: Vec<_> = st
            .repositories
            .roots
            .iter()
            .filter_map(|r| {
                st.runtime
                    .project_root_path(&pid, &r.root_id)
                    .map(|path| (r.root_id.clone(), path))
            })
            .collect();
        let target_res = if let Some(res) = resolve_problem_resource(&roots, &p.uri) {
            if is_library_definition_path(&path) {
                if std::fs::metadata(&path).is_ok_and(|m| m.len() > LSP_MAX_FILE_BYTES as u64) {
                    st.push_toast(
                        format!("Definition target exceeds 2 MiB limit: {}", path.display()),
                        false,
                    );
                    return cx.notify();
                }
                st.runtime
                    .lsp()
                    .mark_read_only_resource(pid.clone(), res.clone());
            }
            res
        } else {
            let Ok(meta) = std::fs::metadata(&path) else {
                st.push_toast(
                    format!("Definition target not found: {}", path.display()),
                    false,
                );
                return cx.notify();
            };
            if !meta.is_file() {
                st.push_toast(
                    format!("Definition target is not a file: {}", path.display()),
                    false,
                );
                return cx.notify();
            }
            if meta.len() > LSP_MAX_FILE_BYTES as u64 {
                st.push_toast(
                    format!("Definition target exceeds 2 MiB limit: {}", path.display()),
                    false,
                );
                return cx.notify();
            }
            let res = ResourceRef {
                root_id: EXTERNAL_DEF_ROOT_ID.to_owned(),
                relative_path: path.to_string_lossy().replace('\\', "/"),
            };
            st.runtime
                .lsp()
                .register_external_definition(pid.clone(), res.clone(), path);
            res
        };
        if st.open_file_tab_for_project(pid, target_res.clone(), cx) {
            st.editor_pending_line = Some((target_res, line));
        }
    });
    true
}

pub(crate) fn read_external_definition_text(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("Failed to open file: {e}"))?;
    let mut bytes = Vec::new();
    file.take(LSP_MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Failed to read file: {e}"))?;
    if bytes.len() > LSP_MAX_FILE_BYTES {
        return Err("File exceeds 2 MiB limit.".to_owned());
    }
    if bytes.contains(&0) {
        return Err("Binary files cannot be opened in the code editor.".to_owned());
    }
    String::from_utf8(bytes).map_err(|_| "File is not valid UTF-8 text.".to_owned())
}
