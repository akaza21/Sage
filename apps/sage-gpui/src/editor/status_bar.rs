//! `24px` Editor status bar under the cards, and unboxed centered Editor welcome screen.

use gpui::{
    Action, AnyElement, App, Context, Entity, Role, SharedString, div, prelude::*, px, svg,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::{FileChange, RootRepositoryStatus};

use crate::popover::PopoverDismissRegistry;
use crate::shell::messages::MESSAGE_LIST_ID;
use crate::shell::{
    OpenCommandPalette, OpenProjectFolder, OpenQuickOpen, OpenSettings, SearchInFiles,
    SwitchToAgentMode, ToggleTerminal, keys_of,
};
use crate::state::{ActiveOverlay, EditorRailTab, FileOption, WorkbenchState};
use crate::theme::{SagePalette, harness_mark};
use crate::ui::{Labeled as _, first_click, key_caps};

use super::EditorView;
use super::file_options::indent_label;
use super::git_rules::{can_sync, is_conflicted, is_staged, is_unstaged, is_untracked};
use super::rail::EditorRail;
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

#[derive(Default)]
pub(super) struct ActiveTabMeta {
    pub(super) language: Option<SharedString>,
    pub(super) line_ending: Option<&'static str>,
    pub(super) encoding: &'static str,
    pub(super) indent: Option<(usize, bool)>,
    pub(super) line_col: Option<(usize, usize)>,
}

pub(super) fn render_status_bar(
    state: &Entity<WorkbenchState>,
    rail: &Entity<EditorRail>,
    meta: ActiveTabMeta,
    palette: SagePalette,
    cx: &mut Context<EditorView>,
) -> AnyElement {
    let (has_folder, branch, dirty_count, overflowed, fallback_line_col) = {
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
        (
            !st.repositories.roots.is_empty(),
            branch,
            dirty,
            overflowed,
            st.active_file_line_col,
        )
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
    let shown_root = state.read(cx).repository_in_front();
    let sync = shown_root.filter(|root| can_sync(root)).map(|root| {
        let (icon, tip) = match &root.upstream {
            Some(upstream) => (AssetIcon::RefreshCw, format!("Sync with {upstream}")),
            None => (AssetIcon::CloudUpload, "Publish Branch".to_owned()),
        };
        let counts = [(root.behind, '↓'), (root.ahead, '↑')];
        let counts = counts.into_iter().filter(|(count, _)| *count > 0);
        let counts: Vec<_> = counts
            .map(|(count, arrow)| format!("{count}{arrow}"))
            .collect();
        (root.root_id.clone(), icon, tip, counts.join(" "))
    });
    let is_syncing = rail.read(cx).git.busy;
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

    let is_code = meta.line_ending.is_some();
    let pick = |id, option, cx: &mut Context<EditorView>| {
        item(id)
            .mx(px(-6.0))
            .labeled(match option {
                FileOption::Indentation => "Select Indentation",
                FileOption::LineEnding => "Select End of Line Sequence",
                FileOption::Encoding => "Select Encoding",
                FileOption::Language => "Select Language Mode",
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |st, cx| {
                    st.overlay = Some(ActiveOverlay::FileOption(option));
                    cx.notify();
                });
            }))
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
        .child(h_flex().min_w_0().when(has_folder, |place| {
            place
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
                .children(sync.map(|(root_id, icon, tip, counts)| {
                    item("editor-status-sync")
                        .flex_shrink_0()
                        .labeled(tip)
                        .when(is_syncing, |button| button.opacity(0.5))
                        .on_click(first_click(cx.listener(move |this, _, _, cx| {
                            this.rail.update(cx, |rail, cx| {
                                rail.git.sync_or_publish(&rail.state, &root_id, cx);
                                if rail.git.question.is_some() {
                                    rail.state.update(cx, |st, cx| {
                                        st.show_editor_side_bar(EditorRailTab::Git, cx)
                                    });
                                }
                            });
                            cx.notify();
                        })))
                        .child(Icon::new(icon).size(px(13.0)))
                        .when(!counts.is_empty(), |button| button.child(counts))
                }))
        }))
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
                    row.child(
                        item("editor-status-line")
                            .mx(px(-6.0))
                            .labeled("Go to Line")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |st, cx| {
                                    st.overlay = Some(ActiveOverlay::GoToLine);
                                    cx.notify();
                                });
                            }))
                            .child(format!("Ln {}, Col {}", line_col.0, line_col.1)),
                    )
                    .children(meta.indent.map(|(size, spaces)| {
                        pick("editor-status-indent", FileOption::Indentation, cx)
                            .child(indent_label(size, spaces))
                    }))
                    .child(
                        pick("editor-status-encoding", FileOption::Encoding, cx)
                            .child(meta.encoding),
                    )
                    .child(pick("editor-status-eol", FileOption::LineEnding, cx).child(eol))
                })
                .children(meta.language.map(|language| {
                    if is_code {
                        pick("editor-status-language", FileOption::Language, cx)
                            .child(language)
                            .into_any_element()
                    } else {
                        language.into_any_element()
                    }
                }))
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
    let st = state.read(cx);
    let has_folder = st.active_project.is_some() && !st.is_active_project_private();
    let changed_files: Vec<_> = if has_folder {
        welcome_modified_files(&st.repositories.roots, 5)
            .into_iter()
            .map(|c| {
                (
                    c.resource.clone(),
                    st.disambiguated_resource_path(&c.resource),
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    let hover = palette.row_hover;
    let commands: [(&str, &dyn Action, bool); 7] = [
        ("Show All Commands", &OpenCommandPalette, true),
        ("Go to File", &OpenQuickOpen, has_folder),
        ("Find in Files", &SearchInFiles, has_folder),
        ("Toggle Terminal", &ToggleTerminal, true),
        ("Show Settings", &OpenSettings, true),
        ("Open Folder", &OpenProjectFolder, true),
        ("Switch to Agent", &SwitchToAgentMode, true),
    ];

    let mut content = v_flex()
        .items_center()
        .gap(px(30.0))
        .w_full()
        .max_w(px(306.0))
        .child(
            svg()
                .path("harnesses/sage-mark.svg")
                .size(px(110.0))
                .text_color(palette.row_selected),
        )
        .child(
            v_flex().w_full().children(
                commands
                    .into_iter()
                    .filter(|(_, _, possible)| *possible)
                    .map(|(label, action, _)| command_row(label, action, palette, cx)),
            ),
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
                    .child(crate::file_icons::render_file_icon(&path, 14.0, &palette))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.0))
                            .text_color(palette.text_secondary)
                            .child(path),
                    ),
            );
        }
        content = content.child(list);
    }

    div()
        .id("editor-empty")
        .size_full()
        .overflow_y_scroll()
        .bg(palette.card)
        .child(h_flex().min_h_full().justify_center().py_4().child(content))
        .into_any_element()
}

fn command_row(
    label: &'static str,
    action: &dyn Action,
    palette: SagePalette,
    cx: &App,
) -> impl IntoElement {
    let run = action.boxed_clone();
    h_flex()
        .id(label)
        .debug_selector(move || format!("editor-start-{label}"))
        .role(Role::Button)
        .aria_label(label)
        .h(px(30.0))
        .px_2()
        .justify_between()
        .rounded(px(6.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .tab_index(0)
        .focus_visible(move |row| row.border_color(palette.accent))
        .cursor_pointer()
        .hover(move |row| row.bg(palette.row_hover))
        .on_click(move |_, window, cx| window.dispatch_action(run.boxed_clone(), cx))
        .text_size(px(13.0))
        .text_color(palette.text_secondary)
        .child(label)
        .child(key_caps(&keys_of(action, cx), palette))
}
