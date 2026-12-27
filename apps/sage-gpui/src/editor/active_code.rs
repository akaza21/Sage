use std::path::PathBuf;
use std::sync::Arc;

use gpui::{App, Entity, FocusHandle, Focusable as _};
use gpui_base::input::EditorState;
use gpui_component::Rope;
use sage_domain::resource::ResourceRef;
use sage_lsp::{ServerId, language_id_for_path, path_to_uri_in_roots};

use super::EditorView;
use super::symbols::DocumentSymbol;
use super::symbols::lsp_bridge::definitions::is_external_definition_resource;
use crate::state::WorkbenchState;

pub(crate) struct ActiveCode {
    pub(crate) text: Rope,
    pub(crate) path: String,
    pub(crate) cursor: (usize, usize),
    pub(crate) focus: FocusHandle,
    pub(crate) symbols: Option<Arc<[DocumentSymbol]>>,
}

impl EditorView {
    pub(crate) fn active_code(&self, cx: &App) -> Option<ActiveCode> {
        let view = self.active_code_view(cx)?;
        let code = view.read(cx);
        let doc = code.document.read(cx);
        Some(ActiveCode {
            text: code.editor.read(cx).text().clone(),
            path: doc.resource.relative_path.clone(),
            cursor: code.cursor_line_col(),
            focus: code.editor.focus_handle(cx),
            symbols: doc.symbols_arc.clone(),
        })
    }

    pub fn active_editor_state(&self, cx: &App) -> Option<Entity<EditorState>> {
        self.active_code_view(cx).map(|v| v.read(cx).editor.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LspDocTarget {
    pub workspace_root: PathBuf,
    pub file_path: PathBuf,
    pub language_id: &'static str,
    pub server_id: ServerId,
    pub uri: lsp_types::Uri,
}

pub(crate) fn workspace_roots_for_state(st: &WorkbenchState, pid: &str) -> Vec<(String, PathBuf)> {
    if st.active_host_id().is_remote() || st.runtime.host_for_project(pid).is_remote() {
        return Vec::new();
    }
    st.repositories
        .roots
        .iter()
        .filter_map(|r| {
            st.runtime
                .project_root_path(pid, &r.root_id)
                .map(|p| (r.root_id.clone(), p))
        })
        .collect()
}

pub(crate) fn workspace_root_for_resource(
    st: &WorkbenchState,
    pid: &str,
    res: &ResourceRef,
) -> Option<(PathBuf, PathBuf)> {
    if st.active_host_id().is_remote() || st.runtime.host_for_project(pid).is_remote() {
        return None;
    }
    if is_external_definition_resource(res) {
        let root = st
            .repositories
            .roots
            .first()
            .and_then(|r| st.runtime.project_root_path(pid, &r.root_id))?;
        let file = st
            .runtime
            .lsp()
            .external_definition_path(pid, res)
            .unwrap_or_else(|| PathBuf::from(&res.relative_path));
        return Some((root, file));
    }
    let root = (!res.is_untitled())
        .then(|| st.runtime.project_root_path(pid, &res.root_id))
        .flatten()?;
    Some((root.clone(), root.join(&res.relative_path)))
}

pub(crate) fn resolve_doc_target(
    st: &WorkbenchState,
    pid: &str,
    res: &ResourceRef,
) -> Option<LspDocTarget> {
    let (workspace_root, file_path) = workspace_root_for_resource(st, pid, res)?;
    let language_id = language_id_for_path(&file_path)?;
    let server = st
        .runtime
        .lsp()
        .preferred_lsp_for_path(&workspace_root, &file_path)?;
    let uri = path_to_uri_in_roots(&file_path, &[&workspace_root]).ok()?;
    Some(LspDocTarget {
        workspace_root,
        file_path,
        language_id,
        server_id: server.id,
        uri,
    })
}
