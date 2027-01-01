use std::ops::Range as ByteRange;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui::{App, Entity, Result, Task, WeakEntity, Window};
use gpui_base::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider, EditorState, HoverProvider, Lsp,
    ToggleCodeActions,
};
use gpui_component::Rope;
use lsp_types::{
    CodeAction, CodeActionOrCommand, CompletionContext, CompletionResponse, CompletionTriggerKind,
    Hover, LocationLink, Range, ShowDocumentParams,
};
use sage_lsp::{
    CancelHandle, LSP_MAX_FILE_BYTES, LspError, ServerId, canonical_uri_key, uri_to_path,
};

use super::CancelOnDrop;
use super::completions::{fitting_completions, is_word_char};
use super::definitions::{
    edits_for_uri, format_hover_markdown, normalize_definition_links, offset_to_utf16_position,
    open_definition_target, prepare_code_action_edits, utf16_range_to_char_range,
};
use super::stream::LspDocSync;
use crate::editor::active_code::LspDocTarget;
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::ui::toast;

const NO_CODE_ACTIONS: &str = "No code actions here.";
const NO_LANGUAGE_SERVER: &str = "No code actions: no language server is ready for this file.";
const CODE_ACTIONS_FAILED: &str = "Code actions didn't load. Try again.";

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
    let context = LspTabContext {
        rt,
        sync,
        target,
        doc_gen,
        expected,
    };
    let p = Rc::new(SageLspProvider(context, weak.clone()));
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

pub(in crate::editor) fn answer_without_code_actions(
    editor: &Entity<EditorState>,
    state: &Entity<WorkbenchState>,
) -> impl Fn(&ToggleCodeActions, &mut Window, &mut App) + 'static {
    let (editor, state) = (editor.clone(), state.clone());
    move |_, _, cx| {
        if editor.read(cx).lsp().code_action_providers.is_empty() {
            toast(&state, NO_CODE_ACTIONS, false, cx);
        }
    }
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

struct SageLspProvider(LspTabContext, WeakEntity<WorkbenchState>);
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
impl SageLspProvider {
    fn find_code_actions(
        &self,
        st: &Entity<EditorState>,
        r: ByteRange<usize>,
        cx: &mut App,
    ) -> Task<Result<Option<Vec<CodeAction>>>> {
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
        let uri = self.0.target.uri.clone();
        lsp_call!(
            self,
            text.len(),
            None,
            cx,
            |m, ws, id, fp, c| m.code_action(ws, id, fp, lr, diags, Some(&c)),
            |items: Option<Vec<CodeActionOrCommand>>| {
                let actions = items.into_iter().flatten().filter_map(|item| match item {
                    CodeActionOrCommand::CodeAction(action) => Some(action),
                    CodeActionOrCommand::Command(_) => None,
                });
                let usable = actions.filter(|action| {
                    let edits = action.edit.as_ref().map(|edit| edits_for_uri(edit, &uri));
                    action.disabled.is_none() && edits.is_some_and(|edits| !edits.is_empty())
                });
                Some(usable.collect())
            }
        )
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
        let (state, tab) = (self.1.clone(), self.0.clone());
        let is_too_large = st.read(cx).text().len() > LSP_MAX_FILE_BYTES;
        let found = self.find_code_actions(&st, r, cx);
        cx.spawn(async move |cx| {
            let found = found.await;
            let answer = match &found {
                _ if !tab.ok() => None,
                Ok(Some(actions)) if !actions.is_empty() => None,
                Ok(None) if !is_too_large => Some((NO_LANGUAGE_SERVER, false)),
                Ok(_) => Some((NO_CODE_ACTIONS, false)),
                Err(_) => Some((CODE_ACTIONS_FAILED, true)),
            };
            if let Some(((words, is_error), state)) = answer.zip(state.upgrade()) {
                cx.update(|cx| toast(&state, words, is_error, cx));
            }
            found.map(Option::unwrap_or_default)
        })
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
                w.defer(cx, move |w, cx| {
                    ed.update(cx, |ed, cx| {
                        let text = ed.text().clone();
                        if let Some(ordered) = prepare_code_action_edits(&text, edits) {
                            ed.apply_lsp_edits(&ordered, w, cx);
                        }
                    });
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
