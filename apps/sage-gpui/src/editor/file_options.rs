//! What a person can choose for the open file: indentation, line ending, encoding and language.

use gpui::{Action, App, Context};
use sage_domain::editor::TextEncoding;

use super::EditorView;
use super::code_document::{CodeDocument, SaveReason};
use super::code_options::CodeOptions;
use super::code_tab::format_line_ending_label;
use super::code_tab_bar::{LANGUAGES, infer_language};
use crate::state::FileOption;

#[derive(Debug, Clone, Copy, PartialEq, Action)]
#[action(namespace = sage_editor, no_json)]
pub struct PickFileOption(pub FileOption);

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FileChange {
    Indent { size: usize, spaces: bool },
    LineEnding(&'static str),
    Encoding(TextEncoding),
    Language(&'static str),
}

pub(crate) struct FileChoice {
    pub(crate) label: String,
    pub(crate) detail: &'static str,
    pub(crate) is_current: bool,
    pub(crate) change: FileChange,
}

#[derive(Default)]
pub(super) struct ChosenForFile {
    pub(super) indent: Option<(usize, bool)>,
    language: Option<&'static str>,
    pub(super) revision: u64,
}

pub(super) fn indent_label(size: usize, spaces: bool) -> String {
    let kind = if spaces { "Spaces" } else { "Tab Size" };
    format!("{kind}: {size}")
}

impl CodeDocument {
    pub(super) fn language(&self) -> &'static str {
        let path = &self.resource.relative_path;
        self.chosen.language.unwrap_or_else(|| infer_language(path))
    }

    pub(super) fn has_other_line_ending(&self) -> bool {
        (self.doc_line_ending == "crlf") != self.is_saved_with_crlf && self.text.contains('\n')
    }

    fn change_option(&mut self, change: FileChange, cx: &mut Context<Self>) {
        if self.loading || self.load_error.is_some() {
            return;
        }
        match change {
            FileChange::Indent { size, spaces } => self.chosen.indent = Some((size, spaces)),
            FileChange::Language(language) => self.chosen.language = Some(language),
            FileChange::LineEnding(ending) => {
                ending.clone_into(&mut self.doc_line_ending);
                self.note_change(cx);
            }
            FileChange::Encoding(encoding) if encoding == self.encoding && !self.saving => return,
            FileChange::Encoding(encoding) => {
                self.next_encoding = Some(encoding);
                self.save(SaveReason::Asked, cx);
            }
        }
        self.chosen.revision += 1;
        cx.notify();
    }
}

impl EditorView {
    pub(crate) fn file_choices(&self, option: FileOption, cx: &App) -> Vec<FileChoice> {
        let Some(view) = self.active_code_view(cx) else {
            return Vec::new();
        };
        let (view, settings) = (view.read(cx), &self.state.read(cx).editor_settings);
        let document = view.document.read(cx);
        match option {
            FileOption::Indentation => {
                let usual = CodeOptions::read(settings, cx);
                let sizes = [2, 4, 8];
                [true, false]
                    .into_iter()
                    .flat_map(|spaces| sizes.map(|size| (size, spaces)))
                    .map(|(size, spaces)| FileChoice {
                        label: indent_label(size, spaces),
                        detail: if (size, spaces) == (usual.tab_size, usual.insert_spaces) {
                            "Default"
                        } else {
                            ""
                        },
                        is_current: (size, spaces)
                            == (view.options.tab_size, view.options.insert_spaces),
                        change: FileChange::Indent { size, spaces },
                    })
                    .collect()
            }
            FileOption::LineEnding => ["lf", "crlf"]
                .map(|ending| {
                    let label = format_line_ending_label(ending);
                    FileChoice {
                        label: label.to_owned(),
                        detail: "",
                        is_current: label == format_line_ending_label(&document.doc_line_ending),
                        change: FileChange::LineEnding(ending),
                    }
                })
                .into(),
            FileOption::Encoding => TextEncoding::ALL
                .map(|encoding| FileChoice {
                    label: encoding.name().to_owned(),
                    detail: "",
                    is_current: encoding == document.encoding,
                    change: FileChange::Encoding(encoding),
                })
                .into(),
            FileOption::Language => LANGUAGES
                .map(|(language, name)| FileChoice {
                    label: name.to_owned(),
                    detail: "",
                    is_current: language == view.language(),
                    change: FileChange::Language(language),
                })
                .into(),
        }
    }

    pub(crate) fn change_active_file(&self, change: FileChange, cx: &mut Context<Self>) {
        if let Some(view) = self.active_code_view(cx) {
            view.update(cx, |view, cx| {
                view.document
                    .update(cx, |document, cx| document.change_option(change, cx));
                view.focus_editor(cx);
            });
        }
    }
}
