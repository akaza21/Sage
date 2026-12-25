use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Sizable as _, h_flex, v_flex};
use sage_core::time::now_millis;

use crate::agent::chat_pane::annotations::{
    AnnotationItem, AnnotationPanelCallbacks, AnnotationPanelProps, AnnotationStatus,
    render_annotation_panel,
};
use crate::agent::chat_pane::selectable_md::{
    AnnotationMark, AnnotationMarkKind, AnnotationMarks, occurrence_from_anchor,
};
use crate::browser::SandboxAnnotationMark;
use crate::theme::SagePalette;
use crate::ui::{toast, words};

use super::AgentRightPane;
use super::artifact_annotations::{ArtifactAnnotationsState, on_pane, on_pane_id};
use super::artifact_db_ops::AnnotationDbOp;
use super::artifact_model::CommentSide;
use super::artifacts::ChatArtifact;

fn mark_meta(version: Option<u64>) -> String {
    version.map_or_else(|| "You · Open".into(), |v| format!("You · Open · v{v}"))
}

fn sandbox_items<'a>(
    annotations: &'a ArtifactAnnotationsState,
    artifact_id: &str,
    version: u64,
    pinned: bool,
) -> Vec<&'a AnnotationItem> {
    let mut open = annotations.store.open_items_for(artifact_id);
    if pinned {
        open.retain(|i| i.version.is_none_or(|v| v == version));
    } else {
        open.sort_by_key(|i| i.version != Some(version));
    }
    open
}

pub(super) fn sandbox_marks_key(
    annotations: &ArtifactAnnotationsState,
    artifact_id: &str,
    version: u64,
    pinned: bool,
) -> u64 {
    let open = sandbox_items(annotations, artifact_id, version, pinned);
    if open.is_empty() {
        return 0;
    }
    let mut h = DefaultHasher::new();
    (version, pinned).hash(&mut h);
    for i in open {
        (&i.id, i.version, &i.anchor, &i.quote, &i.comment).hash(&mut h);
    }
    h.finish().max(1)
}

pub(super) fn sandbox_marks(
    annotations: &ArtifactAnnotationsState,
    artifact_id: &str,
    version: u64,
    pinned: bool,
) -> Vec<SandboxAnnotationMark> {
    sandbox_items(annotations, artifact_id, version, pinned)
        .into_iter()
        .map(|i| SandboxAnnotationMark {
            id: i.id.clone(),
            quote: i.quote.clone(),
            comment: i.comment.clone(),
            meta: mark_meta(i.version),
            occurrence: occurrence_from_anchor(&i.anchor),
        })
        .collect()
}

impl AgentRightPane {
    pub(super) fn artifact_annotation_marks(
        &self,
        artifact_id: &str,
        cx: &Context<Self>,
    ) -> AnnotationMarks {
        let mut marks: Vec<AnnotationMark> = self
            .artifact_annotations
            .store
            .open_items_for(artifact_id)
            .into_iter()
            .map(|i| AnnotationMark {
                id: i.id.clone(),
                quote: i.quote.clone(),
                comment: i.comment.clone(),
                meta: mark_meta(i.version),
                occurrence: occurrence_from_anchor(&i.anchor),
                kind: AnnotationMarkKind::ArtifactComment,
            })
            .collect();
        if let Some(pending) = self.artifact_annotations.pending_mark_for(artifact_id, cx) {
            marks.push(pending);
        }
        let ent = cx.entity().downgrade();
        AnnotationMarks {
            marks: Arc::new(marks),
            on_click: Arc::new(move |id, _, cx| {
                let _ = ent.update(cx, |pane, cx| pane.focus_artifact_annotation(id, cx));
            }),
        }
    }

    pub(super) fn focus_artifact_annotation(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.artifact_annotations.store.get(id).is_none() {
            return;
        }
        let ann = &mut self.artifact_annotations;
        ann.focused_id = Some(id.to_owned());
        ann.focus_nonce = ann.focus_nonce.wrapping_add(1);
        self.artifact_editor.comments_open = true;
        self.artifact_editor.open_menu = None;
        cx.notify();
    }

    pub(super) fn save_edit_artifact_annotation(&mut self, id: String, cx: &mut Context<Self>) {
        let target = self.artifact_annotations.store.get(&id);
        let target = target.map(|i| i.target_id.clone()).filter(|target| {
            self.resolve_active_artifact(cx)
                .is_some_and(|(_, art)| art.from_db && art.id == *target)
        });
        if !self.can_enqueue_annotation_db_op(target.is_some(), cx) {
            return;
        }
        let notes = &mut self.artifact_annotations;
        let text = notes.edit_input.read(cx).value().to_string();
        match notes.store.edit_comment(&id, text) {
            Ok(updated) => {
                notes.editing_id = None;
                if let Some(target) = target.filter(|_| updated)
                    && let Some(comment) = notes.store.get(&id).map(|i| i.comment.clone())
                {
                    let op = AnnotationDbOp::UpdateComment { id, comment };
                    self.enqueue_annotation_db_op(target, op, cx);
                }
                cx.notify();
            }
            Err(msg) => toast(&self.state, msg, true, cx),
        }
    }

    pub(super) fn render_artifact_annotations_panel(
        &self,
        sel: &ChatArtifact,
        empty_hint: &str,
        send_label: Option<&str>,
        p: &SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let notes = &self.artifact_annotations;
        let mut items: Vec<AnnotationItem> = notes
            .store
            .items_for(&sel.id)
            .into_iter()
            .cloned()
            .collect();
        let focused = notes.focused_id.as_deref();
        items.sort_by_key(|i| Some(i.id.as_str()) != focused);
        let (resolved_in, deleted_in, from_db) = (sel.id.clone(), sel.id.clone(), sel.from_db);
        let ent = cx.entity().downgrade();
        let cb = AnnotationPanelCallbacks {
            on_toggle_collapse: on_pane(&ent, |t, _, cx| t.toggle_artifact_comments(cx)),
            on_toggle_show_resolved: on_pane(&ent, |t, _, cx| {
                t.artifact_annotations.show_resolved = !t.artifact_annotations.show_resolved;
                cx.notify();
            }),
            on_toggle_resolve: on_pane_id(&ent, move |t, id, _, cx| {
                if !t.can_enqueue_annotation_db_op(from_db, cx) {
                    return;
                }
                let notes = &mut t.artifact_annotations;
                if let Some(status) = notes.store.toggle_resolved(&id, now_millis()) {
                    if from_db {
                        let resolved = status == AnnotationStatus::Resolved;
                        let op = AnnotationDbOp::Resolve(vec![(id, resolved)]);
                        t.enqueue_annotation_db_op(resolved_in.clone(), op, cx);
                    }
                    cx.notify();
                }
            }),
            on_start_edit: on_pane_id(&ent, |t, id, win, cx| {
                let notes = &mut t.artifact_annotations;
                if let Some(body) = notes.store.get(&id).map(|i| i.comment.clone()) {
                    notes.editing_id = Some(id);
                    notes.edit_input.update(cx, |inp, cx| {
                        inp.set_value(body, win, cx);
                        inp.focus(win, cx);
                    });
                    cx.notify();
                }
            }),
            on_save_edit: on_pane_id(&ent, |t, id, _, cx| t.save_edit_artifact_annotation(id, cx)),
            on_cancel_edit: on_pane(&ent, |t, _, cx| {
                t.artifact_annotations.editing_id = None;
                cx.notify();
            }),
            on_delete: on_pane_id(&ent, move |t, id, _, cx| {
                if !t.can_enqueue_annotation_db_op(from_db, cx) {
                    return;
                }
                let notes = &mut t.artifact_annotations;
                if notes.store.delete(&id) {
                    if notes.editing_id.as_ref() == Some(&id) {
                        notes.editing_id = None;
                    }
                    if from_db {
                        let op = AnnotationDbOp::Delete(id);
                        t.enqueue_annotation_db_op(deleted_in.clone(), op, cx);
                    }
                    cx.notify();
                }
            }),
            on_send_to_chat: on_pane(&ent, |t, _, cx| t.send_artifact_feedback_to_chat(cx)),
        };
        let panel = render_annotation_panel(
            &AnnotationPanelProps {
                id_prefix: "rp-art",
                collapsed: false,
                show_resolved: notes.show_resolved,
                annotations: &items,
                empty_hint,
                editing_id: notes.editing_id.as_deref(),
                edit_input: Some(&notes.edit_input),
                focused_id: focused,
                send_label,
            },
            p,
            cb,
        );
        div()
            .id(("rp-art-annotations-panel-wrap", notes.focus_nonce))
            .debug_selector(|| "rp-art-comments-drawer".into())
            .flex_shrink_0()
            .max_h(px(280.0))
            .overflow_y_scrollbar()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(panel)
            .into_any_element()
    }
}

pub(super) fn render_comment_box(
    pane: &AgentRightPane,
    side: CommentSide,
    line: usize,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let badge = match side {
        CommentSide::Old => format!("Removed L{line}"),
        CommentSide::New => format!("Line L{line}"),
    };
    let actions = h_flex()
        .gap(px(4.0))
        .child(
            Button::new("rp-art-note-cancel")
                .xsmall()
                .ghost()
                .label("Cancel")
                .on_click(cx.listener(|t, _, _, cx| {
                    t.artifact_editor.commenting_target = None;
                    cx.notify();
                })),
        )
        .child(
            Button::new("rp-art-note-submit")
                .xsmall()
                .primary()
                .label("Save comment")
                .on_click(cx.listener(|t, _, win, cx| t.submit_artifact_comment(win, cx))),
        );
    v_flex()
        .mx(px(10.0))
        .my(px(6.0))
        .rounded(px(8.0))
        .bg(p.composer)
        .border_1()
        .border_color(p.accent)
        .child(
            div().px(px(10.0)).pt(px(6.0)).pb(px(2.0)).child(
                Input::new(&pane.artifact_editor.comment_input)
                    .small()
                    .appearance(false),
            ),
        )
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .px(px(10.0))
                .pb(px(6.0))
                .child(words(11.0, p.text_muted, badge))
                .child(actions),
        )
        .into_any_element()
}
