//! Line comments that were not sent when the Changes view went to another file. Each one waits
//! for its own file and chat, and stands above the diff while its file is not in the list.

use gpui::{AnyElement, Context, Window, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;

use sage_gpui_core::diff::line_comment::LineComment;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{copy_and_toast, ghost_icon_button};

use super::AgentRightPane;

const MAX_UNSENT_COMMENTS: usize = 32;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CommentedFile {
    chat_id: Option<String>,
    project_id: String,
    resource: ResourceRef,
}

pub(super) struct UnsentComment {
    id: u64,
    file: CommentedFile,
    comment: LineComment,
    text: String,
}

#[derive(Default)]
pub(super) struct UnsentComments {
    pub(super) picked_file: bool,
    open_in: Option<CommentedFile>,
    waiting: Vec<UnsentComment>,
    next_id: u64,
}

impl AgentRightPane {
    fn commented_file(&self, resource: &ResourceRef, cx: &Context<Self>) -> Option<CommentedFile> {
        let state = self.state.read(cx);
        Some(CommentedFile {
            chat_id: state.active_chat_id.clone(),
            project_id: state.active_project.as_ref()?.id.clone(),
            resource: resource.clone(),
        })
    }

    /// The first message of a new chat gives it an id. Its comments go with it.
    fn move_comments_of_draft(&mut self, cx: &mut Context<Self>) {
        let state = &self.state;
        let Some(chat_id) = state.update(cx, |state, _| state.take_chat_of_draft()) else {
            return;
        };
        let project_id = state.read(cx).strict_project_id_for_chat(&chat_id);
        let waiting = self
            .unsent
            .waiting
            .iter_mut()
            .map(|unsent| &mut unsent.file);
        for file in waiting.chain(&mut self.unsent.open_in) {
            if file.chat_id.is_none() && Some(&file.project_id) == project_id.as_ref() {
                file.chat_id = Some(chat_id.clone());
            }
        }
    }

    /// Keeps the shown file selected until the person picks another one.
    pub(super) fn select_commented_file(&mut self, changes: &[FileChange], cx: &mut Context<Self>) {
        self.move_comments_of_draft(cx);
        let picked = std::mem::take(&mut self.unsent.picked_file);
        if self.diff_surface.comment.is_none() {
            self.unsent.open_in = None;
        } else if self.unsent.open_in.is_none() {
            let shown = self.diff_cache.as_ref().map(|(key, _)| ResourceRef {
                root_id: key.1.clone(),
                relative_path: key.2.clone(),
            });
            self.unsent.open_in = shown.and_then(|file| self.commented_file(&file, cx));
        }
        if picked {
            return;
        }
        let mut files = changes.iter();
        if let Some(open_in) = &self.unsent.open_in {
            if let Some(index) = files.position(|change| change.resource == open_in.resource) {
                self.selected_change_idx = index;
                self.last_change_count = changes.len();
            }
        } else if let Some((shown, _)) = &self.diff_cache
            && let Some(index) = files.position(|change| {
                (&change.resource.root_id, &change.resource.relative_path) == (&shown.1, &shown.2)
            })
        {
            self.selected_change_idx = index;
        }
    }

    pub(super) fn swap_unsent_comment(
        &mut self,
        changes: &[FileChange],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = changes.get(self.selected_change_idx);
        let shown = shown.and_then(|change| self.commented_file(&change.resource, cx));
        let input = self.diff_surface.comment_input.clone();
        if let Some(file) = self
            .unsent
            .open_in
            .take_if(|file| Some(&*file) != shown.as_ref())
        {
            self.clear_diff_cache();
            let text = input.read(cx).value().to_string();
            input.update(cx, |input, cx| input.set_value("", window, cx));
            if let Some(comment) = self.diff_surface.comment.take()
                && !text.trim().is_empty()
            {
                self.unsent.next_id += 1;
                self.unsent.waiting.push(UnsentComment {
                    id: self.unsent.next_id,
                    file,
                    comment,
                    text,
                });
                let over = self
                    .unsent
                    .waiting
                    .len()
                    .saturating_sub(MAX_UNSENT_COMMENTS);
                self.unsent.waiting.drain(..over);
            }
        }
        let mut waiting = self.unsent.waiting.iter();
        if self.diff_surface.comment.is_none()
            && let Some(index) = waiting.position(|unsent| Some(&unsent.file) == shown.as_ref())
        {
            let unsent = self.unsent.waiting.remove(index);
            input.update(cx, |input, cx| input.set_value(unsent.text, window, cx));
            self.diff_surface.comment = Some(unsent.comment);
            let resource = &unsent.file.resource;
            if let Some((key, Ok(patch))) = &self.diff_cache
                && (&key.1, &key.2) == (&resource.root_id, &resource.relative_path)
            {
                self.diff_surface
                    .follow_comment_patch(None, Some(patch.file_diff()));
                self.diff_surface.prepared = None;
            }
            self.unsent.open_in = Some(unsent.file);
        }
    }

    pub(super) fn render_unsent_comments(
        &self,
        changes: &[FileChange],
        p: &SagePalette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let project_id = state.active_project.as_ref().map(|project| &project.id);
        let rows: Vec<_> = self
            .unsent
            .waiting
            .iter()
            .filter(|unsent| {
                let file = &unsent.file;
                file.chat_id == state.active_chat_id
                    && Some(&file.project_id) == project_id
                    && changes
                        .iter()
                        .all(|change| change.resource != file.resource)
            })
            .map(|unsent| {
                let (id, text) = (unsent.id, unsent.text.clone());
                let title = state.disambiguated_tab_title(&unsent.file.resource, false);
                let line = unsent.comment.line;
                let state = self.state.clone();
                h_flex()
                    .debug_selector(move || format!("rp-unsent-comment-{id}"))
                    .gap(px(6.0))
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_color(p.text_muted).child(format!(
                                "{title}:{line} is not in this list. Your comment was not sent:"
                            )))
                            .child(div().text_color(p.text_primary).child(text.clone())),
                    )
                    .child(
                        Button::new(("rp-unsent-copy", id))
                            .label("Copy")
                            .xsmall()
                            .ghost()
                            .on_click(move |_, _, cx| {
                                copy_and_toast(&state, text.clone(), "Copied comment.", cx);
                            }),
                    )
                    .child(
                        ghost_icon_button(
                            ("rp-unsent-discard", id),
                            IconName::Close,
                            "Discard comment",
                        )
                        .on_click(cx.listener(move |pane, _, _, cx| {
                            pane.unsent.waiting.retain(|unsent| unsent.id != id);
                            cx.notify();
                        })),
                    )
            })
            .collect();
        (!rows.is_empty()).then(|| {
            v_flex()
                .id("rp-unsent-comments")
                .flex_shrink_0()
                .max_h(px(160.0))
                .overflow_y_scroll()
                .gap(px(8.0))
                .px(px(12.0))
                .py(px(8.0))
                .border_b_1()
                .border_color(p.hairline)
                .bg(p.subcard)
                .text_size(ui_px(12.0))
                .children(rows)
                .into_any_element()
        })
    }
}
