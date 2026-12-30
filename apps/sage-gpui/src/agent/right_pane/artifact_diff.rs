use std::collections::{HashMap, VecDeque};

use gpui::{
    AnyElement, AppContext as _, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_component::input::{InputState, TextareaState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_core::artifacts::{CreateAnnotationInput, format_line_anchor};
use sage_core::time::now_millis;

use crate::editor::diff_model::{DiffSide, PreparedDiff, PreparedDiffRow};
use crate::editor::diff_render::{unified_line_cells, unified_row_bg};
use crate::editor::diff_syntax::DiffSyntax;
use crate::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};

use super::AgentRightPane;
use super::artifact_comments::{
    PersistedLineNote, persisted_line_notes, render_comment_box, render_persisted_notes,
};
use super::artifact_db_ops::AnnotationDbOp;
use super::artifact_editor::{
    ArtifactComment, ArtifactEditorState, ArtifactViewMode, CommentSide, MAX_DIFF_DISPLAY_LINES,
    quote_line,
};
use super::artifacts::ChatArtifact;
use super::popovers::render_comment_refs;
use crate::ui::{Labeled as _, ghost_icon_button, tinted_icon, toast, words};

pub(super) fn new_artifact_editor(
    window: &mut Window,
    cx: &mut Context<AgentRightPane>,
) -> ArtifactEditorState {
    let editor_input = cx.new(|cx| {
        TextareaState::new(window, cx).placeholder("Edit artifact markdown or diagram source…")
    });
    let comment_input =
        cx.new(|cx| InputState::new(window, cx).placeholder("Add a comment or instruction…"));
    let save_path_input = cx.new(|cx| InputState::new(window, cx).placeholder("docs/plan.md"));
    ArtifactEditorState {
        mode: ArtifactViewMode::Preview,
        active_key: None,
        drafts: HashMap::new(),
        draft_order: VecDeque::new(),
        draft_cap_warned_key: None,
        editor_input,
        comment_input,
        save_path_input,
        commenting_target: None,
        open_menu: None,
        comments_open: false,
        code_gutter_open: false,
        selected_version: None,
        active_selection: None,
        save_form_open: false,
        pending_overwrite_path: None,
        save_task: None,
        pending_sync_editor: None,
        pending_sync_save_path: None,
        suppress_editor_sync: false,
        focus_comment_pending: false,
        focus_save_pending: false,
        focus_editor_pending: false,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "diff view renderer takes artifact, before/after text, comments, and palette"
)]
pub(super) fn render_diff_mode(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    original: &str,
    current: &str,
    is_dirty: bool,
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let prepared = PreparedDiff::from_texts(original, current, MAX_DIFF_DISPLAY_LINES);
    let (added, removed) = (prepared.additions, prepared.deletions);
    let hint = if is_dirty {
        "Click any line gutter to attach a comment"
    } else {
        "No local edits — click any line to comment"
    };
    let banner = h_flex()
        .flex_shrink_0()
        .justify_between()
        .px(px(12.0))
        .py(px(5.0))
        .border_b_1()
        .border_color(p.hairline)
        .text_size(ui_px(11.0))
        .child(div().text_color(p.text_muted).child(hint))
        .when(is_dirty, |d| {
            d.child(
                h_flex()
                    .gap(px(6.0))
                    .font_family(MONO_FONT_FAMILY)
                    .child(div().text_color(p.success).child(format!("+{added}")))
                    .child(div().text_color(p.danger).child(format!("-{removed}"))),
            )
        });
    let rows = render_artifact_rows(
        pane,
        sel,
        &prepared,
        comments,
        true,
        "rp-art-diff-row",
        p,
        cx,
    );
    v_flex()
        .flex_1()
        .min_h_0()
        .child(banner)
        .child(rows)
        .into_any_element()
}

pub(super) fn render_code_comment_gutter(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    current: &str,
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let prepared = PreparedDiff::from_texts(current, current, MAX_DIFF_DISPLAY_LINES);
    render_artifact_rows(
        pane,
        sel,
        &prepared,
        comments,
        false,
        "rp-art-code-ln",
        p,
        cx,
    )
}

pub(super) fn render_comments_drawer(
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let refs: Vec<&ArtifactComment> = comments.iter().collect();
    let count = format!("Comments ({})", comments.len());
    let title = h_flex()
        .gap(px(6.0))
        .child(tinted_icon(AssetIcon::MessageSquare, 12.0, p.accent_text))
        .child(words(11.0, p.text_primary, count).font_weight(FontWeight::SEMIBOLD));
    let close = ghost_icon_button(
        "rp-art-comments-close",
        IconName::Close,
        "Close comments panel",
    )
    .on_click(cx.listener(|t, _, _, cx| t.toggle_artifact_comments(cx)));
    let header = h_flex()
        .px(px(12.0))
        .py(px(6.0))
        .justify_between()
        .border_b_1()
        .border_color(p.hairline)
        .child(title)
        .child(close);
    v_flex()
        .flex_shrink_0()
        .max_h(px(210.0))
        .border_t_1()
        .border_color(p.hairline_strong)
        .bg(p.composer)
        .child(header)
        .child(
            div()
                .id("rp-art-comments-scroll")
                .flex_1()
                .min_h_0()
                .p(px(10.0))
                .overflow_y_scrollbar()
                .child(render_comment_refs(&refs, "drawer", p, cx)),
        )
        .into_any_element()
}

#[expect(
    clippy::too_many_arguments,
    reason = "diff and code line row renderer takes prepared diff, comments, and palette"
)]
fn render_artifact_rows(
    pane: &AgentRightPane,
    sel: &ChatArtifact,
    prepared: &PreparedDiff,
    comments: &[ArtifactComment],
    dual_gutter: bool,
    row_id: &'static str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let persisted = persisted_line_notes(pane, &sel.id);
    let scroll_id = format!("{row_id}-scroll");
    let mut stack = v_flex().w_full();
    let mut rendered_box = false;
    for (idx, row) in prepared.rows.iter().enumerate() {
        let Some((side, ln)) = artifact_comment_target(row) else {
            if let PreparedDiffRow::Banner { message } = row {
                stack = stack.child(
                    div()
                        .px(px(12.0))
                        .py(px(3.0))
                        .text_size(ui_px(12.0))
                        .text_color(p.warning)
                        .child(message.clone()),
                );
            }
            continue;
        };
        let bg = unified_row_bg(row, *p);
        let active_box =
            !rendered_box && pane.artifact_editor.commenting_target == Some((side, ln));
        let line_notes: Vec<&ArtifactComment> = comments
            .iter()
            .filter(|c| c.line == ln && c.side == side)
            .collect();
        let db_notes: Vec<&PersistedLineNote> = persisted
            .iter()
            .filter(|c| c.line == ln && c.side == side)
            .collect();
        stack = stack.child(
            h_flex()
                .id((row_id, idx))
                .debug_selector(move || format!("{row_id}-{ln}"))
                .w_full()
                .px(px(8.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .font_family(MONO_FONT_FAMILY)
                .text_xs()
                .line_height(ui_px(20.0))
                .cursor_pointer()
                .labeled(format!("Comment on line {ln}"))
                .when_some(bg, |d, c| d.bg(c))
                .when(active_box && bg.is_none(), |d| d.bg(p.accent_surface))
                .hover(|h| h.bg(p.row_hover))
                .on_click(cx.listener(move |t, _, _, cx| t.start_artifact_comment(side, ln, cx)))
                .children(unified_line_cells(
                    row,
                    dual_gutter,
                    &DiffSyntax::default(),
                    *p,
                )),
        );
        if active_box {
            rendered_box = true;
            stack = stack.child(render_comment_box(pane, side, ln, p, cx));
        }
        if !db_notes.is_empty() {
            stack = stack.child(
                div()
                    .px(px(12.0))
                    .py(px(3.0))
                    .child(render_persisted_notes(&db_notes, row_id, p, cx)),
            );
        }
        if !line_notes.is_empty() {
            stack = stack.child(div().px(px(12.0)).py(px(3.0)).child(render_comment_refs(
                &line_notes,
                row_id,
                p,
                cx,
            )));
        }
    }
    v_flex()
        .id(SharedString::from(scroll_id))
        .flex_1()
        .min_h_0()
        .py(px(4.0))
        .overflow_y_scrollbar()
        .child(stack)
        .into_any_element()
}

fn artifact_comment_target(row: &PreparedDiffRow) -> Option<(CommentSide, usize)> {
    row.comment_target().map(|(side, line)| match side {
        DiffSide::Old => (CommentSide::Old, line as usize),
        DiffSide::New => (CommentSide::New, line as usize),
    })
}

impl AgentRightPane {
    pub(super) fn start_artifact_comment(
        &mut self,
        side: CommentSide,
        line: usize,
        cx: &mut Context<Self>,
    ) {
        let target = (side, line);
        self.artifact_editor.commenting_target =
            if self.artifact_editor.commenting_target == Some(target) {
                None
            } else {
                self.pin_active_artifact(cx);
                self.artifact_editor.focus_comment_pending = true;
                Some(target)
            };
        cx.notify();
    }

    pub(super) fn submit_artifact_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((side, line)) = self.artifact_editor.commenting_target else {
            return;
        };
        let body = self
            .artifact_editor
            .comment_input
            .read(cx)
            .value()
            .trim()
            .to_owned();
        if body.is_empty() {
            return;
        }
        let Some((chat_id, art)) = self.resolve_active_artifact(cx) else {
            return;
        };
        if !self.can_enqueue_annotation_db_op(art.from_db, cx) {
            return;
        }
        let draft = self.artifact_editor.draft_for(&chat_id, &art.id);
        let source = match (side, draft) {
            (CommentSide::Old, Some(d)) => d.original.as_str(),
            (CommentSide::New, Some(d)) => d.edited.as_str(),
            _ => art.markdown.as_str(),
        };
        let mut quote = quote_line(source, line);
        if quote.trim().is_empty() {
            quote = format!("Line {line}");
        }
        let version = self
            .artifact_editor
            .selected_version
            .unwrap_or(art.version)
            .max(1);
        let (project_id, db_chat_id) = self
            .active_db_context(cx)
            .map(|(p, c, _)| (p, c))
            .unwrap_or_else(|| (String::new(), chat_id));
        let input = CreateAnnotationInput {
            id: String::new(),
            project_id,
            chat_id: db_chat_id,
            artifact_id: art.id.clone(),
            version: Some(i64::from(version)),
            quote,
            anchor: format_line_anchor(line, side == CommentSide::Old),
            comment: body,
            now_ms: now_millis(),
        };
        let saved = match self.artifact_annotations.store.add(input) {
            Ok(note) => note,
            Err(msg) => {
                toast(&self.state, msg, true, cx);
                return;
            }
        };
        if art.from_db {
            self.enqueue_annotation_db_op(art.id, AnnotationDbOp::Add(saved), cx);
        }
        self.artifact_editor
            .comment_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        self.artifact_editor.commenting_target = None;
        cx.notify();
    }

    pub(super) fn remove_persisted_line_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        let from_db = self
            .resolve_active_artifact(cx)
            .filter(|(_, art)| art.from_db)
            .map(|(_, art)| art.id);
        if !self.can_enqueue_annotation_db_op(from_db.is_some(), cx) {
            return;
        }
        if self.artifact_annotations.store.delete(id) {
            if let Some(art_id) = from_db {
                self.enqueue_annotation_db_op(art_id, AnnotationDbOp::Delete(id.to_owned()), cx);
            }
            cx.notify();
        }
    }

    pub(super) fn remove_artifact_comment(&mut self, comment_id: u64, cx: &mut Context<Self>) {
        if let Some(key) = &self.artifact_editor.active_key
            && let Some(draft) = self.artifact_editor.drafts.get_mut(key)
        {
            draft.comments.retain(|c| c.id != comment_id);
            if draft.comments.is_empty() {
                self.artifact_editor.comments_open = false;
            }
            cx.notify();
        }
    }
}
