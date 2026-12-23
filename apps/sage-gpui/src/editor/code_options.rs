//! What the saved editor options mean for the code on screen.

use std::sync::OnceLock;

use gpui::{App, Context, Pixels, SharedString, Window, px};
use gpui_component::ActiveTheme as _;
use gpui_component::input::{EditorState, TabSize};
use sage_workbench_store::{EditorSettings, EditorValue};

const CHOSEN_FONTS: [(&str, &str); 4] = [
    ("cascadiaCode", "Cascadia Code"),
    ("consolas", "Consolas"),
    ("jetbrainsMono", "JetBrains Mono"),
    ("firaCode", "Fira Code"),
];

#[derive(Clone)]
pub(super) struct CodeOptions {
    pub(super) font_family: SharedString,
    pub(super) font_size: f32,
    pub(super) line_height: Pixels,
    pub(super) tab_size: usize,
    pub(super) insert_spaces: bool,
    pub(super) change_bars: bool,
    word_wrap: bool,
    line_numbers: bool,
    pub(super) relative_numbers: bool,
    indent_guides: bool,
    whitespace: bool,
    auto_close: bool,
    pub(super) folding: bool,
}

impl CodeOptions {
    pub(super) fn read(settings: &EditorSettings, cx: &App) -> Self {
        let is_on = |key| settings.get(key) == Some(&EditorValue::Bool(true));
        let number = |key, default| match settings.get(key) {
            Some(EditorValue::Int(value)) => *value,
            _ => default,
        };
        let text = |key| match settings.get(key) {
            Some(EditorValue::Text(value)) => *value,
            _ => "",
        };
        let font_size = number("editor.fontSize", 13) as f32;
        let line_height: f32 = text("editor.lineHeight").parse().unwrap_or(1.65);
        Self {
            font_family: installed_font(text("editor.fontFamily"), cx)
                .map_or_else(|| cx.theme().mono_font_family.clone(), Into::into),
            font_size,
            line_height: px((font_size * line_height).round()),
            tab_size: number("editor.tabSize", 2) as usize,
            insert_spaces: is_on("editor.insertSpaces"),
            change_bars: is_on("editor.gitGutter"),
            word_wrap: is_on("editor.wordWrap"),
            line_numbers: text("editor.lineNumbers") != "off",
            relative_numbers: text("editor.lineNumbers") == "relative",
            indent_guides: is_on("editor.indentGuides"),
            whitespace: is_on("editor.renderWhitespace"),
            auto_close: is_on("editor.autoClosingBrackets"),
            folding: is_on("editor.folding"),
        }
    }

    pub(super) fn apply(
        &self,
        editor: &mut EditorState,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        editor.set_line_number(self.line_numbers, window, cx);
        editor.set_soft_wrap(self.word_wrap, window, cx);
        editor.set_indent_guides(self.indent_guides, window, cx);
        editor.set_show_whitespaces(self.whitespace, window, cx);
        editor.set_auto_close(self.auto_close, window, cx);
        editor.set_folding(self.folding, window, cx);
        editor.set_tab_size(
            TabSize {
                tab_size: self.tab_size,
                hard_tabs: !self.insert_spaces,
            },
            cx,
        );
    }
}

pub(super) fn shows_side_by_side(settings: &EditorSettings) -> bool {
    settings.get("diffEditor.renderSideBySide") == Some(&EditorValue::Bool(true))
}

fn installed_font(choice: &str, cx: &App) -> Option<&'static str> {
    static INSTALLED: OnceLock<Vec<String>> = OnceLock::new();
    let (_, family) = CHOSEN_FONTS.iter().find(|(key, _)| *key == choice)?;
    INSTALLED
        .get_or_init(|| cx.text_system().all_font_names())
        .iter()
        .any(|installed| installed == family)
        .then_some(family)
}
