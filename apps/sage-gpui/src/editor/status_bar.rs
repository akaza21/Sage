//! `24px` Editor status bar under the cards, and unboxed centered Editor welcome screen.

use gpui::{AnyElement, Context, Entity, SharedString, div, prelude::*, px, svg};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::repository::{FileChange, RootRepositoryStatus};
use sage_workbench_store::EditorValue;

use crate::popover::PopoverDismissRegistry;
use crate::shell::messages::MESSAGE_LIST_ID;
use crate::state::{ActiveOverlay, WorkbenchState, prompt_open_project_folder};
use crate::theme::{SagePalette, harness_mark};
use crate::ui::Labeled as _;

use super::EditorView;
use super::git_rules::{is_conflicted, is_staged, is_unstaged, is_untracked};
use super::rail_git_agent_marks::{agent_look, thread_working_here};

/// Returns at most `limit` tracked modified, staged, or conflicted files for the
/// Editor Welcome `"Modified files"` list — strictly excluding untracked files.
pub fn welcome_modified_files(roots: &[RootRepositoryStatus], limit: usize) -> Vec<&FileChange> {
    roots
        .iter()
        .flat_map(|r| r.changes.iter())
        .filter(|c| is_conflicted(c) || is_staged(c) || (is_unstaged(c) && !is_untracked(c)))
        .take(limit)
        .collect()
}

gpui::actions!(editor, [SwitchBranch]);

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
    let (branch, dirty_count, overflowed, fallback_line_col, indent_label) = {
        let st = state.read(cx);
        let branch = st
            .repository_in_front()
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
        (branch, dirty, overflowed, st.active_file_line_col, indent)
    };
    let working = {
        let st = state.read(cx);
        thread_working_here(st).and_then(|thread| {
            let (mark, agent) = agent_look(thread.binding_id.as_deref()?, st);
            Some((
                thread.project_id.clone(),
                thread.thread_id.clone(),
                mark,
                agent,
            ))
        })
    };
    let bell = if state.read(cx).message_list.has_unread() {
        AssetIcon::BellDot
    } else {
        AssetIcon::Bell
    };
    let line_col = meta.line_col.unwrap_or(fallback_line_col);
    let branch_label = if dirty_count > 0 {
        format!("{branch}*")
    } else {
        branch.clone()
    };
    let branch_tip = match (dirty_count, overflowed) {
        (0, _) => format!("{branch}, no changes"),
        (1, false) => format!("{branch}, 1 changed file"),
        (n, more) => format!("{branch}, {n}{} changed files", if more { "+" } else { "" }),
    };
    let item = move |id: &'static str| {
        h_flex()
            .id(id)
            .debug_selector(move || id.to_owned())
            .h(px(20.0))
            .min_w_0()
            .px(px(5.0))
            .gap(px(5.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(gpui::transparent_black())
            .tab_index(0)
            .focus_visible(move |s| s.border_color(palette.accent))
            .cursor_pointer()
            .hover(move |s| s.bg(palette.row_selected).text_color(palette.text_primary))
    };

    h_flex()
        .h(px(28.0))
        .w_full()
        .px(px(6.0))
        .pb(px(4.0))
        .flex_shrink_0()
        .items_center()
        .justify_between()
        .gap_3()
        .text_size(px(12.0))
        .text_color(palette.text_secondary)
        .child(
            item("editor-status-branch")
                .labeled(branch_tip)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |st, cx| st.pick_branch_in_front(cx));
                }))
                .child(
                    Icon::new(AssetIcon::GitBranch)
                        .size(px(13.0))
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().truncate().child(branch_label)),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .children(working.map(|(project, chat, mark, agent)| {
                    item("editor-status-agent")
                        .labeled("Open the chat that works in this folder")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.update(cx, |st, cx| {
                                st.open_chat_in_agent(&project, chat.clone(), cx);
                            });
                        }))
                        .child(harness_mark(&mark, 12.0, &palette))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(format!("{agent} is working here")),
                        )
                })),
        )
        .child(
            h_flex()
                .flex_shrink_0()
                .gap(px(14.0))
                .pr(px(6.0))
                .when_some(meta.line_ending, |row, eol| {
                    row.child(format!("Ln {}, Col {}", line_col.0, line_col.1))
                        .child(
                            item("editor-status-indent")
                                .mx(px(-6.0))
                                .labeled("Change indentation in Settings")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.update(cx, |st, cx| st.open_settings(cx));
                                }))
                                .child(indent_label),
                        )
                        .child("UTF-8")
                        .child(eol)
                })
                .children(meta.language)
                .child(
                    item("editor-status-messages")
                        .labeled("Messages")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let is_open = this.state.read(cx).message_list.is_open;
                            let open = PopoverDismissRegistry::should_open_on_toggle(
                                MESSAGE_LIST_ID,
                                is_open,
                                window,
                                cx,
                            );
                            this.state.update(cx, |st, cx| st.show_messages(open, cx));
                        }))
                        .child(Icon::new(bell).size(px(14.0))),
                ),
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
