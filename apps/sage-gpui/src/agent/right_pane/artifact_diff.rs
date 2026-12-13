//! Unified diff view, Code-mode line-comment gutter, and inline comment mutations for Artifacts.

use std::collections::{HashMap, VecDeque};

use gpui::{
    AnyElement, AppContext as _, Context, Div, FontWeight, InteractiveElement, IntoElement,
    ParentElement, StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputState, TextareaState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::theme::{MONO_FONT_FAMILY, SagePalette};

use super::AgentRightPane;
use super::artifact_editor::{
    ArtifactComment, ArtifactEditorState, ArtifactViewMode, CommentSide, DRAFT_CAP_ERR, DiffRow,
    DiffRowKind, MAX_COMMENTS, MAX_DRAFTS, build_unified_diff, clamp_quote, extract_comment_quote,
};
use super::artifact_toolbar::{render_comment_box, render_comment_refs};

pub(super) fn new_artifact_editor(
    window: &mut Window,
    cx: &mut Context<AgentRightPane>,
) -> ArtifactEditorState {
    let editor_input = cx.new(|cx| {
        TextareaState::new(window, cx).placeholder("Edit artifact markdown or diagram source...")
    });
    let comment_input =
        cx.new(|cx| InputState::new(window, cx).placeholder("Add a comment or instruction..."));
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
        commenting_quote: None,
        open_menu: None,
        comments_open: false,
        code_gutter_open: false,
        selected_version: None,
        active_selection: None,
        save_form_open: false,
        pending_overwrite_path: None,
        save_task: None,
        next_comment_id: 1,
        pending_sync_editor: None,
        pending_sync_save_path: None,
        suppress_editor_sync: false,
        focus_comment_pending: false,
        focus_save_pending: false,
        focus_editor_pending: false,
    }
}

pub(super) fn render_diff_mode(
    pane: &AgentRightPane,
    original: &str,
    current: &str,
    is_dirty: bool,
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let rows = build_unified_diff(original, current);
    let added = rows.iter().filter(|r| r.kind == DiffRowKind::Added).count();
    let removed = rows
        .iter()
        .filter(|r| r.kind == DiffRowKind::Removed)
        .count();
    let banner = h_flex()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .px(px(12.0))
        .py(px(5.0))
        .border_b_1()
        .border_color(p.hairline)
        .text_size(px(11.0))
        .child(div().text_color(p.text_muted).child(if is_dirty {
            "Click any line gutter to attach a comment"
        } else {
            "No local edits — click any line to comment"
        }))
        .when(is_dirty, |d| {
            d.child(
                h_flex()
                    .gap(px(6.0))
                    .font_family(MONO_FONT_FAMILY)
                    .child(div().text_color(p.success).child(format!("+{added}")))
                    .child(div().text_color(p.danger).child(format!("-{removed}"))),
            )
        });
    let general: Vec<&ArtifactComment> = comments.iter().filter(|c| c.line == 0).collect();
    let list = v_flex()
        .id("rp-art-diff-scroll")
        .flex_1()
        .min_h_0()
        .py(px(4.0))
        .overflow_y_scrollbar()
        .when(!general.is_empty(), |d| {
            d.child(
                div()
                    .px(px(10.0))
                    .pb(px(6.0))
                    .child(render_comment_refs(&general, "diff-gen", p, cx)),
            )
        })
        .child(render_gutter_rows(
            pane,
            &rows,
            comments,
            true,
            "rp-art-diff-row",
            p,
            cx,
        ));
    v_flex()
        .flex_1()
        .min_h_0()
        .child(banner)
        .child(list)
        .into_any_element()
}

/// Renders the clean clickable line-comment gutter inside Code mode (never a bottom Preview drawer).
pub(super) fn render_code_comment_gutter(
    pane: &AgentRightPane,
    current: &str,
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let rows = build_unified_diff(current, current);
    v_flex()
        .id("rp-art-code-gutter-scroll")
        .flex_1()
        .min_h_0()
        .py(px(4.0))
        .overflow_y_scrollbar()
        .child(render_gutter_rows(
            pane,
            &rows,
            comments,
            false,
            "rp-art-code-ln",
            p,
            cx,
        ))
        .into_any_element()
}

pub(super) fn render_comments_drawer(
    comments: &[ArtifactComment],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let refs: Vec<&ArtifactComment> = comments.iter().collect();
    let title = h_flex()
        .gap(px(6.0))
        .items_center()
        .child(
            Icon::new(AssetIcon::MessageSquare)
                .size(px(12.0))
                .text_color(p.accent_text),
        )
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .child(format!("Comments ({})", comments.len())),
        );
    let close = Button::new("rp-art-comments-close")
        .xsmall()
        .ghost()
        .compact()
        .icon(IconName::Close)
        .tooltip("Close comments panel")
        .on_click(cx.listener(|t, _, _, cx| t.toggle_artifact_comments(cx)));
    let hdr = h_flex()
        .px(px(12.0))
        .py(px(6.0))
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(p.hairline)
        .child(title)
        .child(close);
    let body = if refs.is_empty() {
        div()
            .text_xs()
            .text_color(p.text_muted)
            .child("Highlight text in Preview or click a line in Code / Diff to add a comment.")
            .into_any_element()
    } else {
        render_comment_refs(&refs, "drawer", p, cx)
    };
    v_flex()
        .id("rp-art-comments-drawer")
        .flex_shrink_0()
        .max_h(px(210.0))
        .border_t_1()
        .border_color(p.hairline_strong)
        .bg(p.composer)
        .child(hdr)
        .child(
            div()
                .id("rp-art-comments-scroll")
                .flex_1()
                .min_h_0()
                .p(px(10.0))
                .overflow_y_scrollbar()
                .child(body),
        )
        .into_any_element()
}

fn render_gutter_rows(
    pane: &AgentRightPane,
    rows: &[DiffRow],
    comments: &[ArtifactComment],
    dual_gutter: bool,
    row_id: &'static str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let mut stack = v_flex().w_full();
    let mut rendered_box = false;
    for (idx, row) in rows.iter().enumerate() {
        let (side, ln) = row.comment_target();
        let (bg, sign, sfg) = match row.kind {
            DiffRowKind::Added => (Some(p.diff_add_bg), "+", p.success),
            DiffRowKind::Removed => (Some(p.diff_del_bg), "-", p.danger),
            DiffRowKind::Context => (None, " ", p.text_dim),
        };
        let active_box =
            !rendered_box && pane.artifact_editor.commenting_target == Some((side, ln));
        let line_notes: Vec<&ArtifactComment> = comments
            .iter()
            .filter(|c| c.line == ln && c.side == side)
            .collect();
        stack = stack.child(
            h_flex()
                .id((row_id, idx))
                .w_full()
                .px(px(8.0))
                .font_family(MONO_FONT_FAMILY)
                .text_size(px(11.5))
                .line_height(px(20.0))
                .cursor_pointer()
                .when_some(bg, |d, c| d.bg(c))
                .when(active_box && bg.is_none(), |d| d.bg(p.accent_surface))
                .hover(|h| h.bg(p.row_hover))
                .on_click(cx.listener(move |t, _, _, cx| t.start_artifact_comment(side, ln, cx)))
                .when(dual_gutter, |d| d.child(line_num_span(row.old_line, p)))
                .child(line_num_span(
                    if dual_gutter {
                        row.new_line
                    } else {
                        row.new_line.or(row.old_line)
                    },
                    p,
                ))
                .when(dual_gutter, |d| {
                    d.child(
                        div()
                            .w(px(14.0))
                            .flex_shrink_0()
                            .text_color(sfg)
                            .child(sign),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(p.text_body)
                        .child(row.text.clone()),
                ),
        );
        if active_box {
            rendered_box = true;
            stack = stack.child(render_comment_box(pane, side, ln, p, cx));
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
    stack.into_any_element()
}

fn line_num_span(num: Option<usize>, p: &SagePalette) -> Div {
    div()
        .w(px(28.0))
        .pr(px(6.0))
        .flex_shrink_0()
        .text_right()
        .text_color(p.text_dim)
        .child(num.map_or_else(String::new, |n| n.to_string()))
}

impl AgentRightPane {
    pub(super) fn start_artifact_comment(
        &mut self,
        side: CommentSide,
        line: usize,
        cx: &mut Context<Self>,
    ) {
        let target = (side, line);
        self.artifact_editor.commenting_quote = None;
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

    /// Starts a highlight-anchored comment from a text selection in Artifact Preview.
    pub(super) fn start_selection_comment(&mut self, quote: String, cx: &mut Context<Self>) {
        self.pin_active_artifact(cx);
        self.artifact_editor.active_selection = None;
        self.artifact_editor.open_menu = None;
        self.artifact_editor.commenting_quote = Some(clamp_quote(&quote));
        self.artifact_editor.commenting_target = Some((CommentSide::New, 0));
        self.artifact_editor.focus_comment_pending = true;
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
        let Some(key) = (!body.is_empty())
            .then(|| self.artifact_editor.active_key.clone())
            .flatten()
        else {
            return;
        };
        let Some(existing_len) = self
            .artifact_editor
            .drafts
            .get(&key)
            .map(|d| d.comments.len())
        else {
            if self.artifact_editor.drafts.len() >= MAX_DRAFTS {
                self.artifact_toast(DRAFT_CAP_ERR, true, cx);
            }
            return;
        };
        if existing_len >= MAX_COMMENTS {
            self.artifact_toast(
                format!("Maximum {MAX_COMMENTS} comments per artifact."),
                true,
                cx,
            );
            return;
        }
        let next_id = self.artifact_editor.next_comment_id;
        let selection_quote = self.artifact_editor.commenting_quote.take();
        let Some(draft) = self.artifact_editor.drafts.get_mut(&key) else {
            return;
        };
        let quote = selection_quote
            .unwrap_or_else(|| extract_comment_quote(&draft.original, &draft.edited, side, line));
        draft.comments.push(ArtifactComment {
            id: next_id,
            side,
            line,
            quote,
            body,
        });
        self.artifact_editor.touch_draft_order(&key);
        self.artifact_editor.next_comment_id = next_id.saturating_add(1);
        self.artifact_editor
            .comment_input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        self.artifact_editor.commenting_target = None;
        cx.notify();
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
