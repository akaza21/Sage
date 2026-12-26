use std::ops::Range as ByteRange;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{
    App, AppContext as _, Entity, FocusHandle, Focusable as _, Result, Task, WeakEntity, Window,
};
use gpui_base::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider, EditorState, HoverProvider, Lsp,
    RopeExt as _,
};
use gpui_component::Rope;
use lsp_types::{
    CodeAction, CodeActionOrCommand, CompletionContext, CompletionResponse,
    DocumentChangeOperation, DocumentChanges, GotoDefinitionResponse, Hover, HoverContents,
    Location, LocationLink, MarkedString, MarkupContent, MarkupKind, OneOf, Range,
    ShowDocumentParams, TextEdit, WorkspaceEdit,
};
use sage_domain::resource::ResourceRef;
use sage_lsp::{
    CancelHandle, LSP_MAX_FILE_BYTES, LspError, ServerId, canonical_uri_key, language_id_for_path,
    path_to_uri, uri_to_path,
};

use super::EditorView;
use super::symbols::DocumentSymbol;
use crate::runtime::{BackendRuntime, resolve_problem_resource};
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
    let uri = path_to_uri(&file_path).ok()?;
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
    target: LspDocTarget,
    doc_gen: Arc<AtomicU64>,
    expected: u64,
    weak: WeakEntity<WorkbenchState>,
) {
    let key = canonical_uri_key(&target.uri);
    let p = Rc::new(SageLspProvider(LspTabContext {
        rt,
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
        let (ctx, cancel) = (ctx.clone(), CancelHandle::new());
        let ($m, t, $c) = (
            Arc::clone(ctx.rt.lsp().manager()),
            ctx.target.clone(),
            cancel.clone(),
        );
        $cx.background_spawn(async move {
            let _guard = CancelOnDrop(cancel);
            let ($ws, $id, $fp) = LspTabContext::target_ref(&t);
            match ctx.rt.tokio_handle().block_on($req) {
                Ok(v) if ctx.ok() => Ok($map(v)),
                Ok(_) | Err(LspError::ServerNotRunning { .. } | LspError::Cancelled) => Ok($empty),
                Err(err) => Err(err)?,
            }
        })
    }};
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
        let p = text.offset_to_position(off);
        lsp_call!(
            self,
            text.len(),
            None,
            cx,
            |m, ws, id, fp, c| m.hover(ws, id, fp, p, Some(&c)),
            |h: Option<Hover>| h.map(format_hover_markdown)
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
        let p = text.offset_to_position(off);
        lsp_call!(
            self,
            text.len(),
            Vec::new(),
            cx,
            |m, ws, id, fp, c| m.definition(ws, id, fp, p, Some(&c)),
            |d: Option<_>| d.map(normalize_definition_links).unwrap_or_default()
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
        let p = text.offset_to_position(off);
        lsp_call!(
            self,
            text.len(),
            CompletionResponse::Array(Vec::new()),
            cx,
            |m, ws, id, fp, c| m.completion(ws, id, fp, p, Some(trig), Some(&c)),
            |r: Option<CompletionResponse>| r
                .unwrap_or_else(|| CompletionResponse::Array(Vec::new()))
        )
    }
    fn is_completion_trigger(&self, _: usize, s: &str, _: &mut App) -> bool {
        s.chars().all(|c| {
            c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '<' | '"' | '/' | '@' | '#')
        })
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
            text.offset_to_position(r.start),
            text.offset_to_position(r.end),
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
                ed.update(cx, |ed, cx| ed.apply_lsp_edits(&edits, w, cx));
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
    if p.external == Some(true)
        || matches!(p.uri.scheme().map(|s| s.as_str()), Some("http" | "https"))
        || canonical_uri_key(&p.uri) == cur_key
    {
        return false;
    }
    let (Some(state), Ok(path)) = (weak.upgrade(), uri_to_path(&p.uri)) else {
        return !p.uri.scheme().is_some_and(|s| s.as_str() == "http")
            && uri_to_path(&p.uri).is_ok();
    };
    let line = p.selection.map(|r| r.start.line as usize + 1);
    state.update(cx, |st, cx| {
        let Some(pid) = st.active_project.as_ref().map(|pr| pr.id.clone()) else {
            return;
        };
        let roots = workspace_roots_for_state(st, &pid);
        if let Some(res) = resolve_problem_resource(&roots, &p.uri) {
            if st.open_file_tab_for_project(pid, res.clone(), cx) {
                st.editor_pending_line = Some((res, line));
            }
        } else {
            let msg = if std::fs::metadata(&path).is_ok_and(|m| m.len() > LSP_MAX_FILE_BYTES as u64)
            {
                "Definition target exceeds 2 MiB limit"
            } else {
                "Definition is outside workspace"
            };
            st.push_toast(format!("{msg}: {}", path.display()), false);
            cx.notify();
        }
    });
    true
}

pub(crate) fn format_hover_markdown(mut hover: Hover) -> Hover {
    let to_md = |m: &MarkedString| match m {
        MarkedString::String(s) => s.clone(),
        MarkedString::LanguageString(ls) => format!("```{}\n{}\n```", ls.language, ls.value),
    };
    let md = match &hover.contents {
        HoverContents::Scalar(s) => to_md(s),
        HoverContents::Array(a) => a.iter().map(to_md).collect::<Vec<_>>().join("\n\n---\n\n"),
        HoverContents::Markup(_) => return hover,
    };
    hover.contents = HoverContents::Markup(MarkupContent {
        kind: MarkupKind::Markdown,
        value: md,
    });
    hover
}

pub(crate) fn normalize_definition_links(resp: GotoDefinitionResponse) -> Vec<LocationLink> {
    let link = |l: Location| LocationLink {
        origin_selection_range: None,
        target_uri: l.uri,
        target_range: l.range,
        target_selection_range: l.range,
    };
    match resp {
        GotoDefinitionResponse::Scalar(l) => vec![link(l)],
        GotoDefinitionResponse::Array(ls) => ls.into_iter().map(link).collect(),
        GotoDefinitionResponse::Link(links) => links,
    }
}

pub(crate) fn edits_for_uri(edit: &WorkspaceEdit, target_uri: &lsp_types::Uri) -> Vec<TextEdit> {
    let (want, mut out) = (canonical_uri_key(target_uri), Vec::new());
    if let Some(changes) = &edit.changes {
        changes
            .iter()
            .filter(|(u, _)| canonical_uri_key(u) == want)
            .for_each(|(_, e)| out.extend(e.iter().cloned()));
    }
    let push = |u: &lsp_types::Uri,
                edits: &[OneOf<TextEdit, lsp_types::AnnotatedTextEdit>],
                out: &mut Vec<TextEdit>| {
        if canonical_uri_key(u) == want {
            out.extend(edits.iter().map(|e| match e {
                OneOf::Left(te) => te.clone(),
                OneOf::Right(a) => a.text_edit.clone(),
            }));
        }
    };
    match &edit.document_changes {
        Some(DocumentChanges::Edits(l)) => l
            .iter()
            .for_each(|e| push(&e.text_document.uri, &e.edits, &mut out)),
        Some(DocumentChanges::Operations(ops)) => ops.iter().for_each(|op| {
            if let DocumentChangeOperation::Edit(e) = op {
                push(&e.text_document.uri, &e.edits, &mut out);
            }
        }),
        None => {}
    }
    out
}
