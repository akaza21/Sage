use gpui::{AnyElement, Context, Styled as _, Window};
use gpui_component::{Icon, IconName};

use crate::state::EditorSideAt;
use crate::theme::SagePalette;
use crate::ui::{ButtonTone, Dialog, dialog_over_window};

use super::EditorView;

pub(super) struct ClosingTabs {
    pub asked: String,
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
        if let Some(index) = tab_ids.iter().position(loses_text) {
            let asked = tab_ids.remove(index);
            self.select_tab(at, asked.clone(), cx);
            if let Some(document) = self.document_of(&asked, cx) {
                document.update(cx, |document, _| document.asked_to_close = true);
            }
            self.closing_tabs = Some(ClosingTabs {
                asked,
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

    fn answer_close_question(&mut self, saves: bool, cx: &mut Context<Self>) {
        let Some(closing) = self.end_close_question(cx) else {
            return;
        };
        if let Some(document) = self.document_of(&closing.asked, cx) {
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
        let dialog = Dialog {
            id: "editor-close-question",
            icon: Icon::new(IconName::TriangleAlert).text_color(palette.warning),
            title: format!("Do you want to save the changes you made to {title}?").into(),
            detail: "Your changes will be lost if you don't save them.".into(),
            buttons: Vec::new(),
            focus: self.question_focus.clone(),
            palette,
        }
        .button(
            "editor-close-save",
            "Save",
            ButtonTone::Primary,
            answer(true),
        )
        .button(
            "editor-close-discard",
            "Don't Save",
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
