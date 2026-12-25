use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use sage_core::artifacts::ArtifactAnnotation;

use crate::agent::chat_pane::selectable_md::{
    AnnotationMark, AnnotationMarks, occurrence_from_anchor,
};
use crate::browser::SandboxAnnotationMark;
use crate::state::citation_format::quote_preview;
use crate::theme::SagePalette;
use crate::ui::{fold_icon, ghost_icon_button, tinted_icon, toast, words};

use super::AgentRightPane;
use super::artifact_annotations::ArtifactAnnotationsState;
use super::artifact_db_ops::AnnotationDbOp;
use super::artifact_model::CommentSide;
use super::artifacts::ChatArtifact;

fn mark_meta(note: &ArtifactAnnotation) -> String {
    format!("You · Open · v{}", note.version)
}

fn sandbox_notes(
    annotations: &ArtifactAnnotationsState,
    artifact_id: &str,
    version: u64,
    pinned: bool,
) -> Vec<ArtifactAnnotation> {
    let is_shown = |note: &ArtifactAnnotation| u64::try_from(note.version) == Ok(version);
    let mut open = annotations.store.open_notes_for(artifact_id);
    if pinned {
        open.retain(is_shown);
    } else {
        open.sort_by_key(|note| !is_shown(note));
    }
    open
}

pub(super) fn sandbox_marks_key(
    annotations: &ArtifactAnnotationsState,
    artifact_id: &str,
    version: u64,
    pinned: bool,
) -> u64 {
    let open = sandbox_notes(annotations, artifact_id, version, pinned);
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
    sandbox_notes(annotations, artifact_id, version, pinned)
        .into_iter()
        .map(|i| SandboxAnnotationMark {
            meta: mark_meta(&i),
            occurrence: occurrence_from_anchor(&i.anchor),
            id: i.id,
            quote: i.quote,
            comment: i.comment,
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
            .open_notes_for(artifact_id)
            .into_iter()
            .map(|i| AnnotationMark {
                footer: format!("{} · Click to open in Comments", mark_meta(&i)),
                occurrence: occurrence_from_anchor(&i.anchor),
                id: i.id,
                quote: i.quote,
                comment: i.comment,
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
        let target = target.map(|i| i.artifact_id.clone()).filter(|target| {
            self.resolve_active_artifact(cx)
                .is_some_and(|(_, art)| art.from_db && art.id == *target)
        });
        if !self.can_enqueue_annotation_db_op(target.is_some(), cx) {
            return;
        }
        let notes = &mut self.artifact_annotations;
        let text = notes.edit_input.read(cx).value();
        match notes.store.edit_comment(&id, &text) {
            Ok(edited) => {
                notes.editing_id = None;
                let comment = edited.map(|note| note.comment.clone());
                if let Some((target, comment)) = target.zip(comment) {
                    let op = AnnotationDbOp::UpdateComment { id, comment };
                    self.enqueue_annotation_db_op(target, op, cx);
                }
                cx.notify();
            }
            Err(msg) => toast(&self.state, msg, true, cx),
        }
    }

    fn start_edit_artifact_annotation(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let notes = &mut self.artifact_annotations;
        if let Some(note) = notes.store.get(id) {
            let comment = note.comment.clone();
            notes.editing_id = Some(id.to_owned());
            notes.edit_input.update(cx, |input, cx| {
                input.set_value(comment, window, cx);
                input.focus(window, cx);
            });
            cx.notify();
        }
    }

    fn change_artifact_note(
        &mut self,
        artifact: &(String, bool),
        change: impl FnOnce(&mut ArtifactAnnotationsState) -> Option<AnnotationDbOp>,
        cx: &mut Context<Self>,
    ) {
        let (artifact_id, from_db) = artifact;
        if !self.can_enqueue_annotation_db_op(*from_db, cx) {
            return;
        }
        if let Some(op) = change(&mut self.artifact_annotations) {
            if *from_db {
                self.enqueue_annotation_db_op(artifact_id.clone(), op, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn render_comments_drawer(
        &self,
        sel: &ChatArtifact,
        empty_hint: &'static str,
        send_label: Option<&str>,
        p: &SagePalette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let state = &self.artifact_annotations;
        let mut notes = state.store.notes_for(&sel.id);
        notes.sort_by_key(|note| Some(&note.id) != state.focused_id.as_ref());
        let (resolved, open): (Vec<_>, Vec<_>) = notes.into_iter().partition(|note| note.resolved);
        let (open_count, resolved_count) = (open.len(), resolved.len());
        let card = |note: &ArtifactAnnotation| self.render_note(sel, note, p, cx);
        let hover = p.row_hover;

        let toggle = h_flex()
            .id("rp-art-ann-panel-toggle")
            .gap(px(6.0))
            .cursor_pointer()
            .px(px(4.0))
            .py(px(3.0))
            .rounded(px(6.0))
            .hover(move |s| s.bg(hover))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_artifact_comments(cx)))
            .child(tinted_icon(fold_icon(true), 13.0, p.text_muted))
            .child(words(12.0, p.text_primary, "Comments").font_semibold())
            .when(open_count > 0, |row| {
                row.child(
                    words(10.5, p.accent_text, open_count.to_string())
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(p.accent_surface)
                        .font_semibold(),
                )
            })
            .when(resolved_count > 0, |row| {
                let count = format!("· {resolved_count} resolved");
                row.child(words(10.5, p.text_muted, count))
            });
        let header = h_flex()
            .w_full()
            .h(px(36.0))
            .px(px(10.0))
            .gap(px(6.0))
            .justify_between()
            .bg(p.subcard)
            .border_t_1()
            .border_color(p.hairline)
            .child(toggle)
            .when(open_count > 0, |row| {
                let label = send_label.map(str::to_owned);
                let label = label.unwrap_or_else(|| format!("Send to Chat ({open_count})"));
                row.child(
                    Button::new("rp-art-ann-send")
                        .debug_selector(|| "rp-art-ann-send".into())
                        .xsmall()
                        .primary()
                        .icon(IconName::ArrowUp)
                        .label(label)
                        .on_click(
                            cx.listener(|this, _, _, cx| this.send_artifact_feedback_to_chat(cx)),
                        ),
                )
            });
        let body = v_flex()
            .w_full()
            .p(px(10.0))
            .gap(px(8.0))
            .when(open_count + resolved_count == 0, |body| {
                body.child(words(12.0, p.text_muted, empty_hint).py(px(8.0)))
            })
            .children(open.iter().map(card))
            .when(resolved_count > 0, |body| {
                body.child(
                    h_flex()
                        .id("rp-art-ann-resolved-hdr")
                        .gap(px(5.0))
                        .pt(px(4.0))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.artifact_annotations.show_resolved ^= true;
                            cx.notify();
                        }))
                        .child(tinted_icon(
                            fold_icon(state.show_resolved),
                            12.0,
                            p.text_muted,
                        ))
                        .child(
                            words(11.0, p.text_muted, format!("Resolved ({resolved_count})"))
                                .font_medium(),
                        ),
                )
                .when(state.show_resolved, |body| {
                    body.children(resolved.iter().map(card))
                })
            });
        div()
            .id(("rp-art-annotations-panel-wrap", state.focus_nonce))
            .debug_selector(|| "rp-art-comments-drawer".into())
            .flex_shrink_0()
            .max_h(px(280.0))
            .overflow_y_scrollbar()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(v_flex().w_full().bg(p.card).child(header).child(body))
            .into_any_element()
    }

    fn render_note(
        &self,
        sel: &ChatArtifact,
        note: &ArtifactAnnotation,
        p: &SagePalette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let state = &self.artifact_annotations;
        let (id, resolved) = (note.id.clone(), note.resolved);
        let artifact = (sel.id.clone(), sel.from_db);
        let is_editing = state.editing_id.as_ref() == Some(&id);
        let focused = state.focused_id.as_ref() == Some(&id);
        let ghost = |name: &str, label| {
            Button::new(format!("rp-art-ann-{name}-{id}"))
                .xsmall()
                .ghost()
                .label(label)
        };
        let (resolve_icon, resolve) = if resolved {
            (IconName::Undo2, "Reopen")
        } else {
            (IconName::CircleCheck, "Resolve")
        };
        let (toggled, edited, saved) = (id.clone(), id.clone(), id.clone());
        let (deleted, toggled_in) = (id.clone(), artifact.clone());
        let actions = h_flex()
            .gap(px(4.0))
            .child(
                ghost("resolve", resolve)
                    .icon(resolve_icon)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let resolve = |state: &mut ArtifactAnnotationsState| {
                            let resolved = state.store.toggle_resolved(&toggled)?;
                            Some(AnnotationDbOp::Resolve(vec![(toggled.clone(), resolved)]))
                        };
                        this.change_artifact_note(&toggled_in, resolve, cx);
                    })),
            )
            .when(!is_editing, |row| {
                let selector = format!("rp-art-ann-edit-{id}");
                row.child(
                    ghost("edit", "Edit")
                        .debug_selector(move || selector)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.start_edit_artifact_annotation(&edited, window, cx);
                        })),
                )
            })
            .child(
                ghost_icon_button(
                    format!("rp-art-ann-del-{id}"),
                    IconName::Delete,
                    "Delete comment",
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let delete = |state: &mut ArtifactAnnotationsState| {
                        state.editing_id.take_if(|editing| *editing == deleted);
                        let is_gone = state.store.delete(&deleted);
                        is_gone.then(|| AnnotationDbOp::Delete(deleted.clone()))
                    };
                    this.change_artifact_note(&artifact, delete, cx);
                })),
            );
        let comment = if is_editing {
            v_flex()
                .w_full()
                .gap(px(6.0))
                .child(
                    div()
                        .w_full()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .bg(p.composer)
                        .border_1()
                        .border_color(p.accent)
                        .child(Input::new(&state.edit_input).small().appearance(false)),
                )
                .child(
                    h_flex()
                        .justify_end()
                        .gap(px(4.0))
                        .child(ghost("edit-cancel", "Cancel").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.artifact_annotations.editing_id = None;
                                cx.notify();
                            },
                        )))
                        .child(
                            Button::new(format!("rp-art-ann-edit-save-{id}"))
                                .debug_selector(|| "ann-edit-save".into())
                                .xsmall()
                                .primary()
                                .label("Save")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.save_edit_artifact_annotation(saved.clone(), cx);
                                })),
                        ),
                )
        } else {
            let color = if resolved {
                p.text_muted
            } else {
                p.text_primary
            };
            words(12.0, color, note.comment.clone()).w_full().min_w_0()
        };
        let meta = h_flex()
            .gap(px(5.0))
            .when(!note.anchor.trim().is_empty(), |row| {
                row.child(
                    words(10.0, p.accent_text, note.anchor.clone())
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(p.accent_surface)
                        .font_semibold(),
                )
            })
            .when(resolved, |row| {
                row.child(words(10.0, p.success, "Resolved"))
            });
        let (border, quote_border) = if resolved {
            (p.hairline, p.hairline_strong)
        } else {
            (p.hairline_strong, p.accent)
        };
        let quote = quote_preview(&note.quote, 120);
        v_flex()
            .id(format!("rp-art-ann-card-{id}"))
            .w_full()
            .p(px(9.0))
            .gap(px(6.0))
            .rounded(px(9.0))
            .bg(p.subcard)
            .border_1()
            .border_color(if focused { p.accent } else { border })
            .when(focused, |card| {
                card.debug_selector(move || format!("ann-focused-card-{id}"))
            })
            .when(resolved, |card| card.opacity(0.76))
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap(px(6.0))
                    .child(meta)
                    .child(actions),
            )
            .child(
                words(11.0, p.text_muted, format!("“{quote}”"))
                    .w_full()
                    .pl(px(8.0))
                    .border_l_2()
                    .border_color(quote_border),
            )
            .child(comment)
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
