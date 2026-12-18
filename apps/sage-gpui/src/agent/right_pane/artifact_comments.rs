//! Artifact Comments drawer (`AnnotationPanel` over the pane's `AnnotationStore`) and the
//! persistent inline highlight marks whose click focuses a comment in it (`PR-06c`).

use std::sync::Arc;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use sage_core::time::now_millis;

use crate::agent::chat_pane::annotations::{
    AnnotationPanelCallbacks, AnnotationPanelProps, AnnotationStatus, render_annotation_panel,
};
use crate::agent::chat_pane::selectable_md::{AnnotationMark, AnnotationMarks};
use crate::theme::SagePalette;
use crate::ui::toast;

use super::AgentRightPane;
use super::artifact_annotations::{on_pane, on_pane_id};
use super::artifacts::ChatArtifact;

impl AgentRightPane {
    /// Marks for `artifact_id`'s open annotations; clicking one focuses it in the Comments drawer.
    pub(super) fn artifact_annotation_marks(
        &self,
        artifact_id: &str,
        cx: &Context<Self>,
    ) -> AnnotationMarks {
        let open = self.artifact_annotations.store.open_items_for(artifact_id);
        let marks = open
            .into_iter()
            .map(|i| AnnotationMark {
                id: i.id.clone(),
                quote: i.quote.clone(),
                comment: i.comment.clone(),
                meta: i
                    .version
                    .map_or("You · Open".into(), |v| format!("You · Open · v{v}")),
            })
            .collect();
        let ent = cx.entity().downgrade();
        AnnotationMarks {
            marks: Arc::new(marks),
            on_click: Arc::new(move |id, _, cx| {
                let _ = ent.update(cx, |pane, cx| pane.focus_artifact_annotation(id, cx));
            }),
        }
    }

    /// Opens the Comments drawer scrolled to the top with `id` listed first and accented.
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
        let text = self
            .artifact_annotations
            .edit_input
            .read(cx)
            .value()
            .to_string();
        match self.artifact_annotations.store.edit_comment(&id, text) {
            Ok(_) => {
                self.artifact_annotations.editing_id = None;
                cx.notify();
            }
            Err(msg) => toast(&self.state, msg, true, cx),
        }
    }

    pub(super) fn render_artifact_annotations_panel(
        &self,
        sel: &ChatArtifact,
        empty_hint: &str,
        p: &SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mut items = self.artifact_annotations.items_for(&sel.id);
        let focused = self.artifact_annotations.focused_id.as_deref();
        if let Some(pos) = items.iter().position(|i| Some(i.id.as_str()) == focused) {
            let item = items.remove(pos);
            items.insert(0, item);
        }
        let (aid_r, aid_d, from_db) = (sel.id.clone(), sel.id.clone(), sel.from_db);
        let ent = cx.entity().downgrade();
        let cb = AnnotationPanelCallbacks {
            on_toggle_collapse: on_pane(&ent, |t, _, cx| t.toggle_artifact_comments(cx)),
            on_toggle_show_resolved: on_pane(&ent, |t, _, cx| {
                t.artifact_annotations.show_resolved = !t.artifact_annotations.show_resolved;
                cx.notify();
            }),
            on_toggle_resolve: on_pane_id(&ent, move |t, id, _, cx| {
                if let Some(st) = t
                    .artifact_annotations
                    .store
                    .toggle_resolved(&id, now_millis())
                {
                    if from_db {
                        t.persist_resolve_annotations_async(
                            aid_r.clone(),
                            vec![(id, st == AnnotationStatus::Resolved)],
                            cx,
                        );
                    }
                    cx.notify();
                }
            }),
            on_start_edit: on_pane_id(&ent, |t, id, win, cx| {
                if let Some(body) = t
                    .artifact_annotations
                    .store
                    .get(&id)
                    .map(|i| i.comment.clone())
                {
                    t.artifact_annotations.editing_id = Some(id);
                    t.artifact_annotations.edit_input.update(cx, |inp, cx| {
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
                if t.artifact_annotations.store.delete(&id) {
                    if t.artifact_annotations.editing_id.as_deref() == Some(id.as_str()) {
                        t.artifact_annotations.editing_id = None;
                    }
                    if from_db {
                        t.persist_delete_annotation_async(aid_d.clone(), id, cx);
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
                show_resolved: self.artifact_annotations.show_resolved,
                annotations: &items,
                empty_hint,
                editing_id: self.artifact_annotations.editing_id.as_deref(),
                edit_input: Some(&self.artifact_annotations.edit_input),
                focused_id: focused,
            },
            p,
            cb,
        );
        div()
            .id((
                "rp-art-annotations-panel-wrap",
                self.artifact_annotations.focus_nonce,
            ))
            .debug_selector(|| "rp-art-comments-drawer".into())
            .flex_shrink_0()
            .max_h(px(280.0))
            .overflow_y_scrollbar()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(panel)
            .into_any_element()
    }
}
