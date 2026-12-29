use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_core::artifacts::{ArtifactAnnotation, StructuredArtifactAnchor, parse_structured_anchor};

use crate::agent::chat_pane::selectable_md::{
    AnnotationMark, AnnotationMarks, occurrence_from_anchor,
};
use crate::browser::SandboxAnnotationMark;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};
use crate::ui::{ghost_icon_button, toast, words};

use super::AgentRightPane;
use super::artifact_annotations::ArtifactAnnotationsState;
use super::artifact_db_ops::AnnotationDbOp;
use super::artifact_model::CommentSide;
use super::popovers::pill_badge;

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
                quote: Arc::new(i.quote),
                comment: i.comment,
                spans_parts: false,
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
                .debug_selector(|| "rp-art-note-submit".into())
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

pub(super) struct PersistedLineNote {
    pub(super) id: String,
    pub(super) side: CommentSide,
    pub(super) line: usize,
    pub(super) quote: String,
    pub(super) body: String,
}

pub(super) fn persisted_line_notes(
    pane: &AgentRightPane,
    artifact_id: &str,
) -> Vec<PersistedLineNote> {
    pane.artifact_annotations
        .store
        .open_notes_for(artifact_id)
        .into_iter()
        .filter_map(|note| match parse_structured_anchor(&note.anchor) {
            Some(StructuredArtifactAnchor::Line { line, is_old }) => Some(PersistedLineNote {
                id: note.id,
                side: if is_old {
                    CommentSide::Old
                } else {
                    CommentSide::New
                },
                line,
                quote: note.quote,
                body: note.comment,
            }),
            _ => None,
        })
        .collect()
}

pub(super) fn render_persisted_notes(
    notes: &[&PersistedLineNote],
    id_prefix: &'static str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let rows = notes.iter().map(|note| {
        let id = note.id.clone();
        let badge = match note.side {
            CommentSide::Old => format!("-L{}", note.line),
            CommentSide::New => format!("L{}", note.line),
        };
        let quote = (!note.quote.is_empty()).then(|| {
            words(10.5, p.text_dim, note.quote.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
        });
        let rm_id = SharedString::from(format!("rp-art-rm-db-{id_prefix}-{id}"));
        let remove = ghost_icon_button(rm_id, IconName::Close, "Remove line comment").on_click(
            cx.listener(move |pane, _, _, cx| pane.remove_persisted_line_comment(&id, cx)),
        );
        let sel = format!("rp-art-line-note-{}", note.id);
        v_flex()
            .debug_selector(move || sel)
            .w_full()
            .p(px(8.0))
            .gap(px(4.0))
            .rounded(px(7.0))
            .bg(p.subcard)
            .border_1()
            .border_color(p.hairline_strong)
            .child(
                h_flex()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(6.0))
                            .child(pill_badge(badge, p))
                            .children(quote),
                    )
                    .child(remove),
            )
            .child(words(12.0, p.text_primary, note.body.clone()))
    });
    v_flex()
        .w_full()
        .gap(px(5.0))
        .children(rows)
        .into_any_element()
}
