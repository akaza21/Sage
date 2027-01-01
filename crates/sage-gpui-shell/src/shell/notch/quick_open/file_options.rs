use gpui::Context;
use gpui_kit_assets::IconName as AssetIcon;

use super::QuickOpen;
use super::entries::{Entry, EntryIcon, Run};
use crate::shell::chat_search_text::find_case_insensitive_match_ranges;
use sage_gpui_core::state::FileOption;

pub(super) const fn hint(option: FileOption) -> &'static str {
    match option {
        FileOption::Indentation => "Select the indentation for this file",
        FileOption::LineEnding => "Select the end of line sequence",
        FileOption::Encoding => "Select the encoding to save this file with",
        FileOption::Language => "Select the language of this file",
    }
}

impl QuickOpen {
    /// Lists the choices that fit and returns the place to start at.
    pub(super) fn find_file_options(
        &mut self,
        option: FileOption,
        query: &str,
        cx: &Context<Self>,
    ) -> usize {
        let choices = self.editor.read(cx).file_choices(option, cx);
        if choices.is_empty() {
            self.note = Some("Open a file in the Editor first.");
        }
        let wanted = query.to_lowercase();
        let choices = choices
            .into_iter()
            .filter(|choice| choice.label.to_lowercase().contains(&wanted));
        let mut in_use = 0;
        self.entries = choices
            .enumerate()
            .map(|(index, choice)| {
                if choice.is_current && query.is_empty() {
                    in_use = index;
                }
                Entry {
                    icon: Some(if choice.is_current {
                        EntryIcon::Glyph(AssetIcon::Check)
                    } else {
                        EntryIcon::Status(None)
                    }),
                    matches: find_case_insensitive_match_ranges(&choice.label, query),
                    label: choice.label,
                    detail: choice.detail.to_owned(),
                    run: Some(Run::ChangeFile(choice.change)),
                    ..Default::default()
                }
            })
            .collect();
        in_use
    }
}
