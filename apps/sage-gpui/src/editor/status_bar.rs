//! Slim `22px` Editor status bar and unboxed centered Editor welcome screen.

use gpui::{AnyElement, Context, Entity, SharedString, div, prelude::*, px, svg};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::repository::{FileChange, RootRepositoryStatus};
use sage_workbench_store::EditorValue;

use crate::state::{ActiveOverlay, EditorRailTab, WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;

use super::EditorView;
use super::git_rules::{is_conflicted, is_staged, is_unstaged_tracked};

/// Returns at most `limit` tracked modified, staged, or conflicted files for the
/// Editor Welcome `"Modified files"` list — strictly excluding untracked files.
pub fn welcome_modified_files(roots: &[RootRepositoryStatus], limit: usize) -> Vec<&FileChange> {
    roots
        .iter()
        .flat_map(|r| r.changes.iter())
        .filter(|c| is_conflicted(c) || is_staged(c) || is_unstaged_tracked(c))
        .take(limit)
        .collect()
}

#[derive(Default, Clone, Copy)]
pub(super) struct ActiveTabMeta {
    pub(super) language: Option<&'static str>,
    pub(super) line_ending: Option<&'static str>,
    pub(super) line_col: Option<(usize, usize)>,
}

pub(super) fn render_status_bar(
    state: &Entity<WorkbenchState>,
    meta: ActiveTabMeta,
    palette: SagePalette,
    cx: &mut Context<EditorView>,
) -> AnyElement {
    let (branch, dirty_count, overflowed, fallback_line_col, terminal_open, indent_label) = {
        let st = state.read(cx);
        let branch = st
            .repositories
            .roots
            .first()
            .and_then(|r| r.branch.clone())
            .unwrap_or_else(|| "no repo".into());
        let dirty: usize = st.repositories.roots.iter().map(|r| r.changes.len()).sum();
        let overflowed = st.repositories.truncated
            || st
                .repositories
                .roots
                .iter()
                .any(|r| r.truncated || r.changes_overflowed);
        let tab_size = match st.editor_settings.get("editor.tabSize") {
            Some(EditorValue::Int(v)) => (*v).clamp(2, 8),
            _ => 2,
        };
        let insert_spaces = match st.editor_settings.get("editor.insertSpaces") {
            Some(EditorValue::Bool(v)) => *v,
            _ => true,
        };
        let indent = if insert_spaces {
            format!("Spaces: {tab_size}")
        } else {
            format!("Tab Size: {tab_size}")
        };
        (
            branch,
            dirty,
            overflowed,
            st.active_file_line_col,
            st.terminal_open,
            indent,
        )
    };
    let line_col = meta.line_col.unwrap_or(fallback_line_col);
    let (git_label, git_color) = match (dirty_count, overflowed) {
        (0, _) => ("Clean".to_owned(), palette.success),
        (n, true) => (format!("{n}+ dirty"), palette.warning),
        (n, false) => (format!("{n} dirty"), palette.warning),
    };
    let hover = palette.row_hover;

    h_flex()
        .h(px(22.0))
        .w_full()
        .px_2()
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap_3()
        .bg(palette.window)
        .border_t_1()
        .border_color(palette.hairline)
        .text_size(px(11.0))
        .text_color(palette.text_muted)
        .child(
            h_flex()
                .id("editor-status-branch")
                .h_full()
                .px_1p5()
                .gap_1p5()
                .items_center()
                .rounded(px(3.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |st, cx| {
                        st.editor_rail_tab = EditorRailTab::Git;
                        st.sidebar_collapsed = false;
                        cx.notify();
                    });
                }))
                .child(
                    Icon::new(AssetIcon::GitBranch)
                        .size(px(12.0))
                        .text_color(palette.text_secondary),
                )
                .child(div().text_color(palette.text_secondary).child(branch))
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .child(div().size(px(6.0)).rounded_full().bg(git_color))
                        .child(div().text_color(git_color).child(git_label)),
                ),
        )
        .child(
            h_flex()
                .h_full()
                .gap_2p5()
                .items_center()
                .child(
                    h_flex()
                        .id("editor-status-terminal")
                        .h_full()
                        .px_1p5()
                        .gap_1()
                        .items_center()
                        .rounded(px(3.0))
                        .cursor_pointer()
                        .text_color(if terminal_open {
                            palette.accent_text
                        } else {
                            palette.text_muted
                        })
                        .hover(move |s| s.bg(hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.update(cx, |st, cx| {
                                st.terminal_open = !st.terminal_open;
                                cx.notify();
                            });
                        }))
                        .child(Icon::new(IconName::SquareTerminal).size(px(12.0)))
                        .child("Terminal"),
                )
                .when_some(meta.line_ending, |row, eol| {
                    row.child(div().child(format!("Ln {}, Col {}", line_col.0, line_col.1)))
                        .child(
                            div()
                                .id("editor-status-indent")
                                .px_1()
                                .rounded(px(3.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |st, cx| st.open_settings(cx));
                                }))
                                .child(indent_label),
                        )
                        .child(div().child("UTF-8"))
                        .child(div().child(eol))
                })
                .when_some(meta.language, |row, lang| {
                    row.child(div().text_color(palette.text_secondary).child(lang))
                }),
        )
        .into_any_element()
}

pub(super) fn render_empty_state(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &mut Context<EditorView>,
) -> AnyElement {
    let (has_proj, changed_files) = {
        let st = state.read(cx);
        let has_proj = st.active_project.is_some() && !st.is_active_project_private();
        let files: Vec<_> = if has_proj {
            welcome_modified_files(&st.repositories.roots, 5)
                .into_iter()
                .map(|c| (c.resource.clone(), c.resource.relative_path.clone()))
                .collect()
        } else {
            Vec::new()
        };
        (has_proj, files)
    };
    let open_st = state.clone();
    let open_quick_st = state.clone();
    let hover = palette.row_hover;

    let mut content = v_flex()
        .items_center()
        .gap_5()
        .w(px(340.0))
        .child(
            svg()
                .path("harnesses/sage-mark.svg")
                .size(px(38.0))
                .text_color(palette.text_dim),
        )
        .child(
            v_flex()
                .w_full()
                .gap_1()
                .child(shortcut_row(
                    "editor-welcome-quick-open",
                    "Quick Open",
                    crate::platform::label("Cmd+P", "Ctrl+P"),
                    palette,
                    cx.listener(move |this, _, _, cx| {
                        if has_proj {
                            this.state.update(cx, |st, cx| {
                                st.overlay = Some(ActiveOverlay::QuickOpen);
                                cx.notify();
                            });
                        } else {
                            prompt_open_project_folder(open_quick_st.clone(), cx);
                        }
                    }),
                ))
                .child(shortcut_row(
                    "editor-welcome-palette",
                    "Command Palette",
                    crate::platform::label("Cmd+Shift+P", "Ctrl+Shift+P"),
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |st, cx| {
                            st.overlay = Some(ActiveOverlay::CommandPalette);
                            cx.notify();
                        });
                    }),
                ))
                .child(shortcut_row(
                    "editor-welcome-open-folder",
                    "Open Folder",
                    "Browse…",
                    palette,
                    move |_, _, cx| prompt_open_project_folder(open_st.clone(), cx),
                ))
                .child(shortcut_row(
                    "editor-welcome-switch-agent",
                    "Switch to Agent",
                    crate::platform::label("Cmd+Shift+E", "Ctrl+Shift+E"),
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |st, cx| {
                            st.set_window_mode(WorkbenchWindowMode::Agent, cx);
                        });
                    }),
                ))
                .child(shortcut_row(
                    "editor-welcome-settings",
                    "Open Settings",
                    crate::platform::label("Cmd+,", "Ctrl+,"),
                    palette,
                    cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |st, cx| st.open_settings(cx));
                    }),
                )),
        );

    if !changed_files.is_empty() {
        let mut list = v_flex().w_full().gap_1().child(
            div()
                .px_2()
                .text_size(px(11.0))
                .text_color(palette.text_dim)
                .child("Modified files"),
        );
        for (idx, (res, path)) in changed_files.into_iter().enumerate() {
            let st = state.clone();
            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("editor-empty-chg-{idx}")))
                    .h(px(26.0))
                    .px_2()
                    .gap_2()
                    .items_center()
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(move |d| d.bg(hover))
                    .on_click(move |_, _, cx| {
                        let r = res.clone();
                        st.update(cx, |s, cx| s.open_file_tab(r, cx));
                    })
                    .child(crate::file_icons::render_file_icon(&path, 12.0, &palette))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_secondary)
                            .child(path),
                    ),
            );
        }
        content = content.child(list);
    }

    div()
        .flex_1()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(palette.card)
        .child(content)
        .into_any_element()
}

fn shortcut_row(
    id: &'static str,
    label: &'static str,
    chord: &'static str,
    palette: SagePalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let hover = palette.row_hover;
    h_flex()
        .id(id)
        .h(px(28.0))
        .px_2()
        .items_center()
        .justify_between()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(on_click)
        .child(
            div()
                .text_xs()
                .text_color(palette.text_secondary)
                .child(label),
        )
        .child(
            div()
                .px_1p5()
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline)
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child(chord),
        )
}
