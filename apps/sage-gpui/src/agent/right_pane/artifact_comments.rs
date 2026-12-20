//! Artifact Comments drawer (`AnnotationPanel` over the pane's `AnnotationStore`), the
//! persistent inline highlight marks whose click focuses a comment in it (`PR-06c`), and the
//! inline comment composer.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Sizable as _, h_flex, v_flex};
use sage_core::time::now_millis;

use crate::agent::chat_pane::annotations::{
    AnnotationPanelCallbacks, AnnotationPanelProps, AnnotationStatus, render_annotation_panel,
};
use crate::agent::chat_pane::selectable_md::{
    AnnotationMark, AnnotationMarks, SelectionCapture, SelectionScope, occurrence_from_anchor,
};
use crate::browser::{SandboxAnnotationMark, SandboxSelectionHandler};
use crate::mermaid::viewers::HtmlLivePreview;
use crate::theme::SagePalette;
use crate::ui::toast;

use super::AgentRightPane;
use super::artifact_annotations::{on_pane, on_pane_id};
use super::artifact_model::{CommentSide, comment_badge_label};
use super::artifacts::ChatArtifact;

fn mark_meta(version: Option<u64>) -> String {
    version.map_or_else(|| "You · Open".into(), |v| format!("You · Open · v{v}"))
}

impl AgentRightPane {
    /// Marks for `artifact_id`'s open annotations; clicking one focuses it in the Comments drawer.
    pub(super) fn artifact_annotation_marks(
        &self,
        artifact_id: &str,
        cx: &Context<Self>,
    ) -> AnnotationMarks {
        let marks = self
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

    pub(super) fn artifact_sandbox_marks(
        &self,
        artifact_id: &str,
        active_version: u32,
        pinned_version: bool,
    ) -> Vec<SandboxAnnotationMark> {
        let active_v = u64::from(active_version.max(1));
        let mut open = self.artifact_annotations.store.open_items_for(artifact_id);
        if pinned_version {
            open.retain(|i| i.version.is_none_or(|v| v == active_v));
        } else {
            open.sort_by_key(|i| u8::from(i.version != Some(active_v)));
        }
        open.into_iter()
            .map(|i| SandboxAnnotationMark {
                id: i.id.clone(),
                quote: i.quote.clone(),
                comment: i.comment.clone(),
                meta: mark_meta(i.version),
                occurrence: occurrence_from_anchor(&i.anchor),
            })
            .collect()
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
        let should_persist = self.artifact_annotations.store.get(&id).is_some_and(|i| {
            self.resolve_active_artifact(cx)
                .is_some_and(|(_, art)| art.from_db && art.id == i.target_id)
        });
        if !self.can_enqueue_annotation_db_op(should_persist, cx) {
            return;
        }
        let text = self
            .artifact_annotations
            .edit_input
            .read(cx)
            .value()
            .to_string();
        match self.artifact_annotations.store.edit_comment(&id, text) {
            Ok(updated) => {
                self.artifact_annotations.editing_id = None;
                if updated
                    && should_persist
                    && let Some((target_id, comment)) = self
                        .artifact_annotations
                        .store
                        .get(&id)
                        .map(|i| (i.target_id.clone(), i.comment.clone()))
                {
                    self.persist_update_annotation_comment_async(target_id, id, comment, cx);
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
                if !t.can_enqueue_annotation_db_op(from_db, cx) {
                    return;
                }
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
                if !t.can_enqueue_annotation_db_op(from_db, cx) {
                    return;
                }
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
                send_label,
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

pub(super) type HtmlLiveSlot = Option<(u64, Result<HtmlLivePreview, String>)>;

pub(super) fn sync_html_live(
    slot: &mut HtmlLiveSlot,
    target: Option<(u64, &str, Vec<SandboxAnnotationMark>)>,
    state: &gpui::Entity<crate::state::WorkbenchState>,
    pane: gpui::WeakEntity<AgentRightPane>,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) {
    match target {
        None => *slot = None,
        Some((key, _, marks)) if slot.as_ref().is_some_and(|(k, _)| *k == key) => {
            if let Some((_, Ok(preview))) = slot.as_mut() {
                preview.sync_marks(marks, cx);
            }
        }
        Some((key, source, marks)) => {
            *slot = None;
            let on_selection: SandboxSelectionHandler = Rc::new(move |sel, cx| {
                let _ = pane.update(cx, |pane, cx| {
                    if let Some(id) = sel.as_ref().and_then(|s| s.clicked_mark_id.as_deref()) {
                        pane.artifact_editor.active_selection = None;
                        pane.focus_artifact_annotation(id, cx);
                        return;
                    }
                    pane.artifact_editor.active_selection =
                        sel.filter(|s| !s.text.is_empty())
                            .map(|s| SelectionCapture {
                                selected_text: s.text,
                                anchor_position: s.anchor,
                                scope: SelectionScope::ArtifactPane,
                                source_range: None,
                                occurrence: Some(s.occurrence),
                            });
                    cx.notify();
                });
            });
            *slot = Some((
                key,
                HtmlLivePreview::start(source, marks, state.clone(), on_selection, window, cx),
            ));
        }
    }
}

pub(super) fn render_comment_box(
    pane: &AgentRightPane,
    side: CommentSide,
    line: usize,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let quote = pane.artifact_editor.commenting_quote.as_deref();
    let badge = comment_badge_label(side, line, quote.is_some(), true);
    let actions = h_flex()
        .gap(px(4.0))
        .child(
            Button::new("rp-art-note-cancel")
                .xsmall()
                .ghost()
                .label("Cancel")
                .on_click(cx.listener(|t, _, _, cx| {
                    t.artifact_editor.commenting_target = None;
                    t.artifact_editor.commenting_quote = None;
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
        .when_some(quote, |d, q| {
            d.child(
                div()
                    .mx(px(10.0))
                    .mt(px(8.0))
                    .pl(px(8.0))
                    .border_l_2()
                    .border_color(p.accent)
                    .text_size(px(11.0))
                    .text_color(p.text_muted)
                    .truncate()
                    .child(q.to_owned()),
            )
        })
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
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child(badge),
                )
                .child(actions),
        )
        .into_any_element()
}
