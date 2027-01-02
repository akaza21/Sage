use std::fmt;
use std::io::Read as _;
use std::ops::{Deref, DerefMut};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use gpui::{App, Entity, EntityId, Task};
use gpui_base::input::RopeExt as _;
use gpui_component::Rope;
use lsp_types::{
    DocumentChangeOperation, DocumentChanges, GotoDefinitionResponse, Hover, HoverContents,
    Location, LocationLink, MarkedString, MarkupContent, MarkupKind, OneOf, Position, Range,
    ShowDocumentParams, TextEdit, WorkspaceEdit,
};
use sage_domain::editor::TextEncoding;
use sage_domain::resource::ResourceRef;
use sage_lsp::{LSP_MAX_FILE_BYTES, canonical_uri_key, uri_to_path_in_roots};

use crate::editor::found_indent::FoundIndent;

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
pub enum FileChange {
    Indent { size: usize, spaces: bool },
    LineEnding(&'static str),
    Encoding(TextEncoding),
    Language(&'static str),
}

#[derive(Default)]
pub(in crate::editor) struct ChosenForFile {
    pub(in crate::editor) indent: Option<(usize, bool)>,
    pub(in crate::editor) found_indent: Option<FoundIndent>,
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
    pub(in crate::editor) persisted_content_rev: Option<u64>,
    pub(in crate::editor) in_flight_write:
        Option<(u64, tokio::sync::watch::Receiver<Option<bool>>)>,
}

impl UnsavedCopy {
    pub(in crate::editor) fn loaded(&mut self, revision: u64, exists: bool, content_rev: u64) {
        self.latest_revision.fetch_max(revision, Ordering::AcqRel);
        self.exists = exists;
        self.persisted_content_rev = exists.then_some(content_rev);
        self.in_flight_write = None;
    }

    pub(in crate::editor) fn next_revision(&mut self) -> u64 {
        self.task = None;
        self.waiting_since = None;
        self.in_flight_write = None;
        self.latest_revision.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(in crate::editor) fn invalidate_persisted(&mut self) {
        self.persisted_content_rev = None;
    }
}

use sage_gpui_core::runtime::resolve_problem_resource;
use sage_gpui_core::state::WorkbenchState;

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
    let (pid, roots) = {
        let st = state.read(cx);
        let Some(pid) = st.active_project.as_ref().map(|pr| pr.id.clone()) else {
            return true;
        };
        if st.active_host_id().is_remote() || st.runtime.host_for_project(&pid).is_remote() {
            return true;
        }
        let roots = crate::editor::active_code::workspace_roots_for_state(st, &pid);
        (pid, roots)
    };
    let root_refs: Vec<&Path> = roots.iter().map(|(_, p)| p.as_path()).collect();
    let Ok(path) = uri_to_path_in_roots(&p.uri, &root_refs) else {
        return true;
    };
    let position = p.selection.map(|range| range.start);
    let uri = p.uri.clone();
    let (in_ws_res, is_lib) = (
        resolve_problem_resource(&roots, &uri),
        is_library_definition_path(&path),
    );
    if let Some(res) = in_ws_res.as_ref().filter(|_| !is_lib) {
        let res = res.clone();
        state.update(cx, |st, cx| {
            if st.active_project.as_ref().is_some_and(|p| p.id == pid)
                && st.open_file_tab_for_project(pid, res.clone(), cx)
            {
                st.editor_pending_line = Some((res, position));
            }
        });
        return true;
    }
    let state_ent = state.clone();
    cx.spawn(async move |cx| {
        let bg_path = path.clone();
        let meta = cx
            .background_executor()
            .spawn(async move { std::fs::metadata(&bg_path) })
            .await;
        state_ent.update(cx, |st, cx| {
            if !st.active_project.as_ref().is_some_and(|p| p.id == pid) {
                return;
            }
            if let Some(res) = in_ws_res {
                if meta.is_ok_and(|m| m.len() > LSP_MAX_FILE_BYTES as u64) {
                    st.push_toast(
                        format!("Definition target exceeds 2 MiB limit: {}", path.display()),
                        false,
                    );
                    return cx.notify();
                }
                st.runtime
                    .lsp()
                    .mark_read_only_resource(pid.clone(), res.clone());
                if st.open_file_tab_for_project(pid, res.clone(), cx) {
                    st.editor_pending_line = Some((res, position));
                }
                return;
            }
            let Ok(meta) = meta else {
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
            if st.open_file_tab_for_project(pid, res.clone(), cx) {
                st.editor_pending_line = Some((res, position));
            }
        });
    })
    .detach();
    true
}

pub(crate) fn offset_to_utf16_position(rope: &Rope, offset: usize) -> Position {
    let clamped = offset.min(rope.len());
    let point = rope.offset_to_point(clamped);
    let line = rope.slice_line(point.row);
    let col_bytes = point.column.min(line.len());
    let utf16_col = line.byte_to_utf16_idx(col_bytes);
    Position::new(point.row as u32, utf16_col as u32)
}

pub(crate) fn utf16_position_to_offset(rope: &Rope, pos: &Position) -> usize {
    let row = pos.line as usize;
    if row >= rope.lines_len() {
        return rope.len();
    }
    let line = rope.slice_line(row);
    let clamped_utf16 = (pos.character as usize).min(line.len_utf16());
    let byte_col = line.utf16_to_byte_idx(clamped_utf16);
    rope.line_start_offset(row) + byte_col
}

pub(crate) fn utf16_position_to_char_position(rope: &Rope, pos: &Position) -> Position {
    let row = pos.line as usize;
    if row >= rope.lines_len() {
        return *pos;
    }
    let line = rope.slice_line(row);
    let clamped_utf16 = (pos.character as usize).min(line.len_utf16());
    let byte_col = line.utf16_to_byte_idx(clamped_utf16);
    let char_col = line.byte_to_char_idx(byte_col);
    Position::new(pos.line, char_col as u32)
}

pub(crate) fn utf16_range_to_char_range(rope: &Rope, range: Range) -> Range {
    Range::new(
        utf16_position_to_char_position(rope, &range.start),
        utf16_position_to_char_position(rope, &range.end),
    )
}

pub(crate) fn prepare_code_action_edits(
    rope: &Rope,
    edits: Vec<TextEdit>,
) -> Option<Vec<TextEdit>> {
    let pos_key = |p: Position| (p.line, p.character);
    let mut converted: Vec<(usize, TextEdit)> = edits
        .into_iter()
        .enumerate()
        .map(|(idx, mut te)| {
            te.range = utf16_range_to_char_range(rope, te.range);
            (idx, te)
        })
        .collect();
    if converted
        .iter()
        .any(|(_, te)| pos_key(te.range.start) > pos_key(te.range.end))
    {
        return None;
    }
    converted.sort_by_key(|(idx, te)| (pos_key(te.range.start), pos_key(te.range.end), *idx));
    if converted
        .windows(2)
        .any(|pair| pos_key(pair[0].1.range.end) > pos_key(pair[1].1.range.start))
    {
        return None;
    }
    converted.reverse();
    Some(converted.into_iter().map(|(_, te)| te).collect())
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
    let want = canonical_uri_key(target_uri);
    let text_edits = |edits: &[OneOf<TextEdit, lsp_types::AnnotatedTextEdit>]| {
        let edits = edits.iter().map(|edit| match edit {
            OneOf::Left(edit) => edit.clone(),
            OneOf::Right(annotated) => annotated.text_edit.clone(),
        });
        edits.collect::<Vec<_>>()
    };
    let by_file: Option<Vec<_>> = match (&edit.document_changes, &edit.changes) {
        (Some(DocumentChanges::Edits(files)), _) => files
            .iter()
            .map(|file| Some((&file.text_document.uri, text_edits(&file.edits))))
            .collect(),
        (Some(DocumentChanges::Operations(ops)), _) => ops
            .iter()
            .map(|op| match op {
                DocumentChangeOperation::Edit(file) => {
                    Some((&file.text_document.uri, text_edits(&file.edits)))
                }
                DocumentChangeOperation::Op(_) => None,
            })
            .collect(),
        (None, Some(files)) => files
            .iter()
            .map(|(uri, e)| Some((uri, e.clone())))
            .collect(),
        (None, None) => None,
    };
    by_file
        .filter(|files| files.iter().all(|(uri, _)| canonical_uri_key(uri) == want))
        .map(|files| files.into_iter().flat_map(|(_, edits)| edits).collect())
        .unwrap_or_default()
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
