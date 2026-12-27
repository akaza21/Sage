use std::ops::Range as ByteRange;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{App, Entity, FocusHandle, Focusable as _, Result, Task, WeakEntity, Window};
use gpui_base::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider, EditorState, HoverProvider, Lsp,
};
use gpui_component::Rope;
use lsp_types::{
    CodeAction, CodeActionOrCommand, CompletionContext, CompletionResponse, CompletionTriggerKind,
    Hover, LocationLink, Range, ShowDocumentParams,
};
use sage_domain::resource::ResourceRef;
use sage_lsp::{
    CancelHandle, LSP_MAX_FILE_BYTES, LspError, ServerId, canonical_uri_key, language_id_for_path,
    path_to_uri_in_roots, uri_to_path,
};

use super::EditorView;
use super::symbols::DocumentSymbol;
use super::symbols::lsp_bridge::LspDocSync;
use super::symbols::lsp_bridge::completions::{fitting_completions, is_word_char};
use super::symbols::lsp_bridge::definitions::{
    edits_for_uri, format_hover_markdown, is_external_definition_resource,
    normalize_definition_links, offset_to_utf16_position, open_definition_target,
    prepare_code_action_edits, utf16_range_to_char_range,
};
use crate::runtime::BackendRuntime;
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

pub(crate) fn attach_lsp_providers(
    lsp: &mut Lsp,
    rt: BackendRuntime,
    sync: LspDocSync,
    target: LspDocTarget,
    doc_gen: Arc<AtomicU64>,
    expected: u64,
    weak: WeakEntity<WorkbenchState>,
) {
    let key = canonical_uri_key(&target.uri);
    let p = Rc::new(SageLspProvider(LspTabContext {
        rt,
        sync,
        target,
        doc_gen,
        expected,
    }));
    lsp.hover_provider = Some(p.clone());
    lsp.definition_provider = Some(p.clone());
    lsp.completion_provider = Some(p.clone());
    lsp.code_action_providers = vec![p];
    lsp.show_document = Some(Rc::new(move |pm, _, cx| {
        handle_show_document(&weak, &key, pm, cx)
    }));
}

pub(crate) fn clear_lsp_providers(lsp: &mut Lsp) {
    lsp.hover_provider = None;
    lsp.definition_provider = None;
    lsp.completion_provider = None;
    lsp.show_document = None;
    lsp.code_action_providers.clear();
}

#[derive(Clone)]
struct LspTabContext {
    rt: BackendRuntime,
    sync: LspDocSync,
    target: LspDocTarget,
    doc_gen: Arc<AtomicU64>,
    expected: u64,
}
impl LspTabContext {
    fn ok(&self) -> bool {
        self.doc_gen.load(Ordering::Acquire) == self.expected
    }
    fn target_ref(t: &LspDocTarget) -> (&Path, ServerId, &Path) {
        (&t.workspace_root, t.server_id, &t.file_path)
    }
}
struct CancelOnDrop(CancelHandle);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

macro_rules! lsp_call {
    ($this:expr, $len:expr, $empty:expr, $cx:expr, |$m:ident, $ws:ident, $id:ident, $fp:ident, $c:ident| $req:expr, $map:expr) => {{
        let ctx = &$this.0;
        if !ctx.ok() || $len > LSP_MAX_FILE_BYTES {
            return Task::ready(Ok($empty));
        }
        let ctx = ctx.clone();
        $cx.spawn(async move |_| {
            let cancel = CancelHandle::new();
            let ($m, sync, t, $c) = (
                Arc::clone(ctx.rt.lsp().manager()),
                ctx.sync.clone(),
                ctx.target.clone(),
                cancel.clone(),
            );
            let _guard = CancelOnDrop(cancel);
            let join = ctx.rt.tokio_handle().spawn(async move {
                if !sync.flush().await {
                    return Err(LspError::Cancelled);
                }
                let ($ws, $id, $fp) = LspTabContext::target_ref(&t);
                $req.await.map($map)
            });
            match join.await {
                Ok(Ok(v)) if ctx.ok() => Ok(v),
                Ok(Ok(_)) | Ok(Err(LspError::ServerNotRunning { .. } | LspError::Cancelled)) => {
                    Ok($empty)
                }
                Ok(Err(err)) => Err(err)?,
                Err(join_err) => Err(std::io::Error::other(join_err))?,
            }
        })
    }};
}

fn completion_context(asked: CompletionContext) -> CompletionContext {
    let mark = asked.trigger_character.filter(|typed| {
        let mut chars = typed.chars();
        chars.next().is_some_and(|c| !is_word_char(c)) && chars.next().is_none()
    });
    CompletionContext {
        trigger_kind: if mark.is_some() {
            CompletionTriggerKind::TRIGGER_CHARACTER
        } else {
            CompletionTriggerKind::INVOKED
        },
        trigger_character: mark,
    }
}

struct SageLspProvider(LspTabContext);
impl HoverProvider for SageLspProvider {
    fn hover(
        &self,
        text: &Rope,
        off: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let p = offset_to_utf16_position(text, off);
        let rope_copy = text.clone();
        lsp_call!(
            self,
            text.len(),
            None,
            cx,
            |m, ws, id, fp, c| m.hover(ws, id, fp, p, Some(&c)),
            |h: Option<Hover>| h.map(|mut hover| {
                if let Some(range) = hover.range {
                    hover.range = Some(utf16_range_to_char_range(&rope_copy, range));
                }
                format_hover_markdown(hover)
            })
        )
    }
}
impl DefinitionProvider for SageLspProvider {
    fn definitions(
        &self,
        text: &Rope,
        off: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let p = offset_to_utf16_position(text, off);
        let rope_copy = text.clone();
        let cur_key = canonical_uri_key(&self.0.target.uri);
        lsp_call!(
            self,
            text.len(),
            Vec::new(),
            cx,
            |m, ws, id, fp, c| m.definition(ws, id, fp, p, Some(&c)),
            |d: Option<_>| d
                .map(|resp| {
                    normalize_definition_links(resp)
                        .into_iter()
                        .map(|mut link| {
                            if canonical_uri_key(&link.target_uri) == cur_key {
                                link.target_range =
                                    utf16_range_to_char_range(&rope_copy, link.target_range);
                                link.target_selection_range = utf16_range_to_char_range(
                                    &rope_copy,
                                    link.target_selection_range,
                                );
                            }
                            link
                        })
                        .collect()
                })
                .unwrap_or_default()
        )
    }
}
impl CompletionProvider for SageLspProvider {
    fn completions(
        &self,
        text: &Rope,
        off: usize,
        trig: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let p = offset_to_utf16_position(text, off);
        let rope_copy = text.clone();
        let trig = completion_context(trig);
        lsp_call!(
            self,
            text.len(),
            CompletionResponse::Array(Vec::new()),
            cx,
            |m, ws, id, fp, c| m.completion(ws, id, fp, p, Some(trig), Some(&c)),
            |r: Option<CompletionResponse>| fitting_completions(&rope_copy, off, r)
        )
    }
    fn is_completion_trigger(&self, _: usize, s: &str, _: &mut App) -> bool {
        !s.is_empty()
            && s.chars()
                .all(|c| is_word_char(c) || matches!(c, '.' | ':' | '<' | '"' | '/' | '@' | '#'))
    }
}
impl CodeActionProvider for SageLspProvider {
    fn id(&self) -> gpui::SharedString {
        self.0.target.server_id.id().into()
    }
    fn code_actions(
        &self,
        st: Entity<EditorState>,
        r: ByteRange<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<CodeAction>>> {
        let text = st.read(cx).text().clone();
        let lr = Range::new(
            offset_to_utf16_position(&text, r.start),
            offset_to_utf16_position(&text, r.end),
        );
        let diags: Vec<_> = self
            .0
            .rt
            .lsp()
            .diagnostics()
            .file_diagnostics(&self.0.target.workspace_root, &self.0.target.uri)
            .into_iter()
            .map(|d| d.diagnostic)
            .filter(|d| d.range.end >= lr.start && d.range.start <= lr.end)
            .collect();
        lsp_call!(
            self,
            text.len(),
            Vec::new(),
            cx,
            |m, ws, id, fp, c| m.code_action(ws, id, fp, lr, diags, Some(&c)),
            |items: Option<Vec<CodeActionOrCommand>>| items
                .into_iter()
                .flatten()
                .filter_map(|i| match i {
                    CodeActionOrCommand::CodeAction(a) => Some(a),
                    _ => None,
                })
                .collect()
        )
    }
    fn perform_code_action(
        &self,
        ed: Entity<EditorState>,
        action: CodeAction,
        _: bool,
        w: &mut Window,
        cx: &mut App,
    ) -> Task<Result<()>> {
        if self.0.ok()
            && let Some(edit) = action.edit
        {
            let edits = edits_for_uri(&edit, &self.0.target.uri);
            if !edits.is_empty() {
                ed.update(cx, |ed, cx| {
                    let text = ed.text().clone();
                    if let Some(ordered) = prepare_code_action_edits(&text, edits) {
                        ed.apply_lsp_edits(&ordered, w, cx);
                    }
                });
            }
        }
        Task::ready(Ok(()))
    }
}

fn handle_show_document(
    weak: &WeakEntity<WorkbenchState>,
    cur_key: &str,
    p: &ShowDocumentParams,
    cx: &mut App,
) -> bool {
    let Some(state) = weak.upgrade() else {
        return !p.uri.scheme().is_some_and(|s| s.as_str() == "http")
            && uri_to_path(&p.uri).is_ok();
    };
    open_definition_target(&state, cur_key, p, cx)
}
