//! VS Code-style Search details (`…`): `files to include` / `files to exclude` glob fields and
//! the "Use exclude settings and ignore files" toggle, plus the panel's status line.

use gpui::{Context, Div, Entity, Window, accesskit::Toggled, div, prelude::*, px};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_workspace::search::{WorkspaceSearchOptions, search_globs};

use crate::runtime::MAX_SEARCH_MATCHES;
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

use super::code_tab_find_view::field;
use super::rail::EditorRail;

const USE_EXCLUDES_LABEL: &str = "Use exclude settings and ignore files";

pub(super) struct SearchFilters {
    pub(super) details_open: bool,
    pub(super) include_input: Entity<InputState>,
    pub(super) exclude_input: Entity<InputState>,
    use_exclude_settings: bool,
}

/// Rounded composer-colored field around a borderless `Input`, with an optional leading icon.
pub(super) fn input_shell(
    input: &Entity<InputState>,
    leading: Option<IconName>,
    [height, text_px]: [f32; 2],
    palette: SagePalette,
) -> Div {
    h_flex()
        .flex_1()
        .min_w_0()
        .h(px(height))
        .px(px(9.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(7.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline_strong)
        .children(leading.map(|icon| {
            Icon::new(icon)
                .size(px(14.0))
                .flex_shrink_0()
                .text_color(palette.text_muted)
        }))
        .child(
            div().flex_1().min_w_0().child(
                Input::new(input)
                    .small()
                    .appearance(false)
                    .bordered(false)
                    .cleanable(true)
                    .text_size(px(text_px))
                    .p_0(),
            ),
        )
}

impl SearchFilters {
    pub(super) fn new(window: &mut Window, cx: &mut Context<EditorRail>) -> Self {
        let field = |hint: &str, window: &mut Window, cx: &mut Context<EditorRail>| {
            let hint = hint.to_owned();
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        Self {
            details_open: false,
            include_input: field("e.g. src/**, *.rs, !tests/**", window, cx),
            exclude_input: field("e.g. **/*.snap, target", window, cx),
            use_exclude_settings: true,
        }
    }

    /// Engine options for the given flags and these fields; hidden fields still apply, as in VS Code.
    pub(super) fn options(
        &self,
        [case_sensitive, whole_word, use_regex]: [bool; 3],
        cx: &Context<EditorRail>,
    ) -> WorkspaceSearchOptions {
        let (include_patterns, exclude_patterns) = search_globs(
            &self.include_input.read(cx).value(),
            &self.exclude_input.read(cx).value(),
        );
        WorkspaceSearchOptions {
            case_sensitive,
            whole_word,
            use_regex,
            include_patterns,
            exclude_patterns,
            include_ignored: !self.use_exclude_settings,
        }
    }

    pub(super) fn render_details(&self, palette: SagePalette, cx: &mut Context<EditorRail>) -> Div {
        let caption = |text: &'static str| {
            div()
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child(text)
        };
        let on = self.use_exclude_settings;
        let tone = if on {
            palette.accent
        } else {
            palette.hairline_strong
        };
        let field = |input| h_flex().child(field(input, false, palette));
        let check = div()
            .mt(px(1.0))
            .size(px(14.0))
            .flex_shrink_0()
            .rounded(px(3.0))
            .border_1()
            .border_color(tone)
            .when(on, |el| {
                el.bg(palette.accent).child(
                    Icon::new(IconName::Check)
                        .size(px(12.0))
                        .text_color(palette.text_inverse),
                )
            });
        v_flex()
            .flex_shrink_0()
            .pl(px(24.0))
            .pr(px(10.0))
            .gap(px(4.0))
            .child(caption("files to include"))
            .child(field(&self.include_input))
            .child(caption("files to exclude"))
            .child(field(&self.exclude_input))
            .child(
                h_flex()
                    .id("srch-use-excludes")
                    .labeled(USE_EXCLUDES_LABEL)
                    .aria_selected(on)
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .mt(px(4.0))
                    .gap(px(8.0))
                    .items_start()
                    .cursor_pointer()
                    .text_size(px(12.0))
                    .text_color(palette.text_secondary)
                    .child(check)
                    .child(div().flex_1().min_w_0().child(USE_EXCLUDES_LABEL))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let filters = &mut this.search.filters;
                        filters.use_exclude_settings = !filters.use_exclude_settings;
                        this.search.rerun_if_ran(&this.state, cx);
                    })),
            )
    }
}

pub(super) fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub(super) fn counted_results([found, files]: [usize; 2]) -> String {
    let results = counted(found, "result", "results");
    format!("{results} in {}", counted(files, "file", "files"))
}

/// `loading` carries the number of matches found so far.
pub(super) fn status_label(
    loading: Option<usize>,
    error: Option<&str>,
    ran: bool,
    count: [usize; 2],
    [truncated, capped]: [bool; 2],
) -> Option<String> {
    Some(match (loading, error) {
        (Some(0), _) => "Searching…".to_owned(),
        (Some(found), _) => format!("Searching… {}", counted(found, "result", "results")),
        (None, Some(error)) => error.to_owned(),
        _ if !ran => return None,
        _ if count[0] == 0 && !truncated => "No results found. Review your settings for configured exclusions and check your gitignore files.".to_owned(),
        _ => {
            let note = if capped {
                format!(" (stopped at {MAX_SEARCH_MATCHES}, narrow the search to see the rest)")
            } else if truncated {
                " (not every file was read)".to_owned()
            } else {
                String::new()
            };
            format!("{}{note}", counted_results(count))
        }
    })
}
