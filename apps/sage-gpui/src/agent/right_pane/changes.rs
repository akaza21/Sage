//! Changes lens toolbar, strictly chat-scoped change collection, and layout (`R01–R03`).

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::repository::FileChange;

use crate::editor::rail_git_tree::{format_right_pane_changes_count, is_root_truncated};
use crate::loading::render_list_skeleton;
use crate::runtime::MAX_GIT_CHANGES;
use crate::state::{WorkbenchState, git_status_is_staged, git_status_is_unstaged};
use crate::theme::SagePalette;

use super::change_list::render_change_list;
use super::diff_view::render_diff_panel;
use super::file_list::render_file_list;
use super::header_model::ChangeScope;
use super::popovers::RightPopover;
use super::{AgentRightPane, empty_state};
use crate::ui::icon_button;

/// Collects file changes for `scope`.
///
/// `ThisTurn` and `ThisChat` are strictly chat-scoped via `chat_edited_files` and never fall back
/// to workspace-wide Git status. Only `Unstaged` and `Staged` read repository status entries.
pub(super) fn collect_changes(s: &WorkbenchState, scope: ChangeScope) -> Vec<FileChange> {
    let repo_iter = s.repositories.roots.iter().flat_map(|r| r.changes.iter());
    match scope {
        ChangeScope::ThisTurn => {
            let mut edited = s.right_pane_this_turn().1;
            edited.truncate(MAX_GIT_CHANGES);
            edited
        }
        ChangeScope::ThisChat => {
            let mut edited = s.active_chat_edited_files(false);
            edited.truncate(MAX_GIT_CHANGES);
            edited
        }
        ChangeScope::Unstaged => repo_iter
            .filter(|c| git_status_is_unstaged(&c.worktree_status))
            .take(MAX_GIT_CHANGES)
            .cloned()
            .collect(),
        ChangeScope::Staged => repo_iter
            .filter(|c| git_status_is_staged(&c.index_status))
            .take(MAX_GIT_CHANGES)
            .cloned()
            .collect(),
    }
}

impl AgentRightPane {
    pub(super) fn sync_changes(
        &mut self,
        expanded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<[FileChange]> {
        apply_pending_diff_focus(self, cx);
        let changes = collect_changes(self.state.read(cx), self.scope);
        self.sync_active_diff(&changes, window, cx);
        self.sync_diff_prepared(expanded);
        self.sync_change_list(changes.len(), expanded);
        changes.into()
    }
}

/// Consumes `pending_right_pane_diff` (`S-141`), switching `scope` if needed so the requested
/// file's diff opens directly in the Agent right-pane Changes tab without switching to Editor mode.
fn apply_pending_diff_focus(pane: &mut AgentRightPane, cx: &mut Context<AgentRightPane>) {
    let state = pane.state.read(cx);
    let active = state.active_chat_id.as_ref();
    if active.is_some_and(|chat_id| !state.chat_pages.contains_key(chat_id)) {
        return;
    }
    let (target, prioritize_turn) = pane.state.update(cx, |s, _| {
        let target = s.pending_right_pane_diff.take();
        let prio = std::mem::take(&mut s.pending_right_pane_prefer_turn)
            || s.active_right_pane_pinned_turn().is_some();
        (target, prio)
    });
    let Some(target) = target else {
        return;
    };
    let s = pane.state.read(cx);
    let scopes = if prioritize_turn {
        [
            ChangeScope::ThisTurn,
            ChangeScope::ThisChat,
            ChangeScope::Unstaged,
            ChangeScope::Staged,
            pane.scope,
        ]
    } else {
        [
            pane.scope,
            ChangeScope::ThisTurn,
            ChangeScope::ThisChat,
            ChangeScope::Unstaged,
            ChangeScope::Staged,
        ]
    };
    for scope in scopes {
        let list = collect_changes(s, scope);
        if let Some(idx) = list.iter().position(|c| {
            c.resource.root_id == target.root_id && c.resource.relative_path == target.relative_path
        }) {
            pane.scope = scope;
            pane.selected_change_idx = idx;
            pane.reveal_change(None);
            pane.unsent.picked_file = true;
            pane.last_change_count = list.len();
            pane.clear_diff_cache();
            if scope != ChangeScope::ThisTurn {
                pane.state
                    .update(cx, |st, _| st.right_pane_diff_turn_id = None);
            }
            return;
        }
    }
}

pub(super) fn counts_this_chat(state: &WorkbenchState) -> bool {
    let chat = state.active_chat_id.as_deref();
    chat.is_some_and(|chat| state.is_counting_edits(chat))
}

pub(super) fn total_stats(changes: &[FileChange]) -> (u64, u64) {
    changes.iter().fold((0, 0), |(adds, dels), change| {
        (
            adds + change.additions.unwrap_or(0),
            dels + change.deletions.unwrap_or(0),
        )
    })
}

pub(super) fn render_changes_view(
    pane: &AgentRightPane,
    changes: &Rc<[FileChange]>,
    expanded: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let toolbar = render_changes_toolbar(pane, changes, expanded, p, cx);
    let refreshing = pane.state.read(cx).is_git_auto_refreshing();
    let body = if changes.is_empty() && refreshing {
        div()
            .debug_selector(|| "rp-changes-loading-skeleton".to_owned())
            .flex_1()
            .min_h_0()
            .p(px(12.0))
            .child(render_list_skeleton(
                "changes-loading-skeleton",
                4,
                *p,
                true,
            ))
            .into_any_element()
    } else if changes.is_empty() {
        let ent = cx.entity();
        let is_counting =
            pane.scope == ChangeScope::ThisChat && counts_this_chat(pane.state.read(cx));
        let message = if is_counting {
            "Looking for edits in older turns…"
        } else {
            pane.scope.empty_message()
        };
        empty_state(IconName::Replace, message, p)
            .child(
                Button::new("rp-empty-refresh")
                    .icon(IconName::RefreshCw)
                    .label("Refresh")
                    .xsmall()
                    .ghost()
                    .on_click(move |_, _, cx| ent.update(cx, |t, cx| t.refresh_changes(cx))),
            )
            .into_any_element()
    } else if expanded {
        let rail = pane
            .show_file_list
            .then(|| render_file_list(pane, changes, p, cx));
        h_flex()
            .items_stretch()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .children(rail)
            .child(render_diff_panel(pane, changes, p, cx))
            .into_any_element()
    } else {
        render_change_list(pane, changes.clone(), p, cx)
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(toolbar)
        .children(pane.render_unsent_comments(changes, p, cx))
        .child(body)
        .into_any_element()
}

fn render_changes_toolbar(
    pane: &AgentRightPane,
    changes: &[FileChange],
    expanded: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement {
    let count = changes.len();
    let is_counting = pane.scope == ChangeScope::ThisChat && counts_this_chat(pane.state.read(cx));
    let is_truncated = {
        let st = pane.state.read(cx);
        match pane.scope {
            ChangeScope::Unstaged | ChangeScope::Staged => {
                st.repositories.truncated
                    || st.repositories.roots.iter().any(is_root_truncated)
                    || count >= MAX_GIT_CHANGES
            }
            ChangeScope::ThisTurn => st.right_pane_this_turn().1.len() > MAX_GIT_CHANGES,
            ChangeScope::ThisChat => {
                is_counting || st.active_chat_edited_files(false).len() > MAX_GIT_CHANGES
            }
        }
    };
    let count_label = format_right_pane_changes_count(count, MAX_GIT_CHANGES, is_truncated);
    let (adds, dels) = total_stats(changes);
    let sel_res = changes
        .get(pane.selected_change_idx)
        .map(|c| c.resource.clone());
    let e_sc = cx.entity();
    let e_vo = cx.entity();
    let editor_st = pane.state.clone();
    let scope_open = pane.open_popover == Some(RightPopover::Scope);
    let vo_open = pane.open_popover == Some(RightPopover::ViewOpts);

    let open_btn =
        crate::agent::widgets::open_in_editor_button("rp-open-in-editor", sel_res, editor_st);

    h_flex()
        .h(px(40.0))
        .flex_shrink_0()
        .items_center()
        .gap(px(4.0))
        .px(px(8.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(
            h_flex()
                .id("rp-scope-btn")
                .h(px(28.0))
                .pl(px(10.0))
                .pr(px(8.0))
                .gap(px(6.0))
                .rounded(px(7.0))
                .bg(if scope_open { p.fill_soft } else { p.row_hover })
                .cursor_pointer()
                .on_click(move |_, win, cx| {
                    e_sc.update(cx, |t, cx| {
                        let open = t.open_popover == Some(RightPopover::Scope);
                        let id = super::popovers::right_popover_id(RightPopover::Scope);
                        t.open_popover =
                            crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                                id, open, win, cx,
                            )
                            .then_some(RightPopover::Scope);
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(pane.scope.label()),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child(count_label),
                )
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(11.0))
                        .text_color(p.text_secondary),
                ),
        )
        .child(step_file_btn(
            "rp-prev-file",
            IconName::ChevronUp,
            "Previous file",
            count.saturating_sub(1),
            count,
            p,
            cx,
        ))
        .child(step_file_btn(
            "rp-next-file",
            IconName::ChevronDown,
            "Next file",
            1,
            count,
            p,
            cx,
        ))
        .child(div().flex_1())
        .child(
            h_flex()
                .gap(px(6.0))
                .mr(px(4.0))
                .text_size(px(12.0))
                .when(!is_counting, |lines| {
                    lines
                        .child(div().text_color(p.success).child(format!("+{adds}")))
                        .child(div().text_color(p.danger).child(format!("−{dels}")))
                }),
        )
        .child(if expanded {
            open_btn.label("Open in Editor")
        } else {
            open_btn
        })
        .child(
            icon_button(
                "rp-view-opts-btn",
                Icon::new(IconName::Settings2).size(px(14.0)),
                "View options",
            )
            .text_color(if vo_open {
                p.text_primary
            } else {
                p.text_secondary
            })
            .hover(|h| h.bg(p.row_hover))
            .when(vo_open, |d| d.bg(p.fill_soft))
            .on_click(move |_, win, cx| {
                e_vo.update(cx, |t, cx| {
                    let open = t.open_popover == Some(RightPopover::ViewOpts);
                    let id = super::popovers::right_popover_id(RightPopover::ViewOpts);
                    t.open_popover = crate::popover::PopoverDismissRegistry::should_open_on_toggle(
                        id, open, win, cx,
                    )
                    .then_some(RightPopover::ViewOpts);
                    cx.notify();
                });
            }),
        )
}

fn step_file_btn(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    delta: usize,
    count: usize,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Stateful<Div> {
    let ent = cx.entity();
    let icon = Icon::new(icon).size(px(12.0));
    let btn = icon_button(id, icon, label)
        .debug_selector(move || id.into())
        .text_color(p.text_secondary);
    btn.hover(|h| h.bg(p.row_hover)).on_click(move |_, _, cx| {
        if count > 0 {
            ent.update(cx, |t, cx| {
                t.open_change((t.selected_change_idx + delta) % count, None, cx);
            });
        }
    })
}
