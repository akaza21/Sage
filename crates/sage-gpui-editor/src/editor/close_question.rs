use gpui::{AnyElement, App, Context, Styled as _, Window};
use gpui_component::{Icon, IconName};

use sage_gpui_core::state::{EditorSideAt, EditorTab};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{ButtonTone, Dialog, dialog_over_window};

use super::EditorView;

pub(super) struct ClosingTabs {
    pub asked: String,
    loses_comment: bool,
    at: EditorSideAt,
    rest: Vec<String>,
}

impl EditorView {
    pub(super) fn request_close_tabs(
        &mut self,
        at: EditorSideAt,
        mut tab_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.use_side(at, cx);
        self.show_center(cx);
        self.end_close_question(cx);
        let state = self.state.read(cx);
        let loses_text = |tab_id: &String| {
            let mut tabs = state.editor_tabs.iter();
            !state.is_open_on_both_sides(tab_id)
                && tabs.any(|tab| tab.id == *tab_id && tab.is_unsaved())
        };
        let loses = |tab_id: &String| loses_text(tab_id) || self.loses_comment(at, tab_id, cx);
        if let Some(index) = tab_ids.iter().position(loses) {
            let asked = tab_ids.remove(index);
            let loses_comment = self.loses_comment(at, &asked, cx);
            self.select_tab(at, asked.clone(), cx);
            if let Some(document) = self.document_of(&asked, cx) {
                document.update(cx, |document, _| document.asked_to_close = true);
            }
            self.closing_tabs = Some(ClosingTabs {
                asked,
                loses_comment,
                at,
                rest: tab_ids,
            });
        } else {
            self.state.update(cx, |state, cx| {
                for tab_id in &tab_ids {
                    state.close_tab_on_active_side(tab_id, cx);
                }
            });
        }
        cx.notify();
    }

    pub(super) fn end_close_question(&mut self, cx: &mut Context<Self>) -> Option<ClosingTabs> {
        let closing = self.closing_tabs.take()?;
        if let Some(document) = self.document_of(&closing.asked, cx) {
            document.update(cx, |document, cx| {
                document.asked_to_close = false;
                document.auto_save_soon(cx);
            });
        }
        Some(closing)
    }

    fn loses_comment(&self, at: EditorSideAt, tab_id: &str, cx: &App) -> bool {
        let shown = self.diff_tabs.get(&(at, tab_id.to_owned()));
        let of_review = self.unfinished_reviews.iter().filter(|(chat, _)| {
            tab_id == EditorTab::REVIEW_ID && self.review_chat.as_ref() == Some(chat)
        });
        shown
            .into_iter()
            .chain(of_review.map(|(_, view)| view))
            .any(|view| view.read(cx).has_unsent_comment(cx))
    }

    fn answer_close_question(&mut self, saves: bool, cx: &mut Context<Self>) {
        let Some(closing) = self.end_close_question(cx) else {
            return;
        };
        if closing.loses_comment {
            self.diff_tabs.remove(&(closing.at, closing.asked.clone()));
            self.use_side(closing.at, cx);
            self.state.update(cx, |state, cx| {
                state.close_tab_on_active_side(&closing.asked, cx);
            });
        } else if let Some(document) = self.document_of(&closing.asked, cx) {
            document.update(cx, |document, cx| match saves {
                true => document.save_and_close(cx),
                false => document.discard_and_close(cx),
            });
        }
        self.request_close_tabs(closing.at, closing.rest, cx);
    }

    pub(super) fn render_close_question(
        &mut self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let closing = self.closing_tabs.as_ref()?;
        let tabs = &self.state.read(cx).editor_tabs;
        let title = tabs
            .iter()
            .find(|tab| tab.id == closing.asked)?
            .title
            .clone();
        let answer = |saves| {
            let view = cx.weak_entity();
            move |_: &mut Window, cx: &mut gpui::App| {
                let _ = view.update(cx, |view, cx| view.answer_close_question(saves, cx));
            }
        };
        let cancel = {
            let view = cx.weak_entity();
            move |_: &mut Window, cx: &mut gpui::App| {
                let _ = view.update(cx, |view, cx| {
                    if let Some(closing) = view.end_close_question(cx) {
                        view.select_tab(closing.at, closing.asked, cx);
                    }
                    cx.notify();
                });
            }
        };
        let (question, detail, discard) = if closing.loses_comment {
            (
                format!("Do you want to discard your comment in {title}?"),
                "You started a comment and did not send it.",
                "Discard",
            )
        } else {
            (
                format!("Do you want to save the changes you made to {title}?"),
                "Your changes will be lost if you don't save them.",
                "Don't Save",
            )
        };
        let mut dialog = Dialog {
            id: "editor-close-question",
            icon: Icon::new(IconName::TriangleAlert).text_color(palette.warning),
            title: question.into(),
            detail: detail.into(),
            buttons: Vec::new(),
            focus: self.question_focus.clone(),
            palette,
        };
        if !closing.loses_comment {
            dialog = dialog.button(
                "editor-close-save",
                "Save",
                ButtonTone::Primary,
                answer(true),
            );
        }
        let dialog = dialog
            .button(
                "editor-close-discard",
                discard,
                ButtonTone::Plain,
                answer(false),
            )
            .button(
                "editor-close-cancel",
                "Cancel",
                ButtonTone::Plain,
                cancel.clone(),
            );
        Some(dialog_over_window(dialog, cancel, window, cx))
    }
}
