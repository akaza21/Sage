//! Changes lens toolbar, strictly chat-scoped change collection, and layout (`R01–R03`).

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::repository::FileChange;

use crate::runtime::MAX_GIT_CHANGES;
use crate::state::{WorkbenchState, chat_edited_files};
use crate::theme::SagePalette;

use super::diff_view::render_diff_panel;
use super::file_list::render_file_list;
use super::popovers::RightPopover;
use super::{AgentRightPane, empty_state, icon_btn};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum ChangeScope {
    ThisTurn,
    #[default]
    ThisChat,
    Unstaged,
    Staged,
}

impl ChangeScope {
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::ThisTurn => "This turn",
            Self::ThisChat => "This chat",
            Self::Unstaged => "Unstaged",
            Self::Staged => "Staged",
        }
    }

    pub(super) const fn empty_message(self) -> &'static str {
        match self {
            Self::ThisTurn => "No files edited in this turn yet.",
            Self::ThisChat => "No files edited in this chat yet.",
            Self::Unstaged => "No unstaged changes in this workspace.",
            Self::Staged => "No staged changes in this workspace.",
        }
    }
}

/// Collects file changes for `scope`.
///
/// `ThisTurn` and `ThisChat` are strictly chat-scoped via `chat_edited_files` and never fall back
/// to workspace-wide Git status. Only `Unstaged` and `Staged` read repository status entries.
pub(super) fn collect_changes(s: &WorkbenchState, scope: ChangeScope) -> Vec<FileChange> {
    let repo_iter = s.repositories.roots.iter().flat_map(|r| r.changes.iter());
    match scope {
        ChangeScope::ThisTurn | ChangeScope::ThisChat => {
            let Some(pid) = s.active_project.as_ref().map(|p| p.id.as_str()) else {
                return Vec::new();
            };
            let Some(loaded) = s
                .active_chat_id
                .as_deref()
                .and_then(|id| s.chat_pages.get(id))
            else {
                return Vec::new();
            };
            let repo_changes: Vec<FileChange> = repo_iter.cloned().collect();
            let last_turn_only = scope == ChangeScope::ThisTurn;
            let mut edited = chat_edited_files(pid, loaded, last_turn_only, &repo_changes);
            edited.truncate(MAX_GIT_CHANGES);
            edited
        }
        ChangeScope::Unstaged => repo_iter
            .filter(|c| !c.worktree_status.trim().is_empty())
            .take(MAX_GIT_CHANGES)
            .cloned()
            .collect(),
        ChangeScope::Staged => repo_iter
            .filter(|c| !matches!(c.index_status.trim(), "" | "?"))
            .take(MAX_GIT_CHANGES)
            .cloned()
            .collect(),
    }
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
    changes: &[FileChange],
    expanded: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let toolbar = render_changes_toolbar(pane, changes, expanded, p, cx);
    let body = if changes.is_empty() {
        let ent = cx.entity();
        let refresh_label = if pane.is_git_refreshing() {
            "Refreshing…"
        } else {
            "Refresh"
        };
        empty_state(IconName::Replace, pane.scope.empty_message(), p)
            .child(
                Button::new("rp-empty-refresh")
                    .icon(IconName::RefreshCw)
                    .label(refresh_label)
                    .xsmall()
                    .ghost()
                    .on_click(move |_, _, cx| ent.update(cx, |t, cx| t.refresh_changes(cx))),
            )
            .into_any_element()
    } else {
        let list = pane
            .show_file_list
            .then(|| render_file_list(pane, changes, expanded, p, cx));
        let diff = render_diff_panel(pane, changes, expanded, p, cx);
        let layout = if expanded { h_flex() } else { v_flex() };
        layout
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .when_some(list, |c, el| c.child(el))
            .child(diff)
            .into_any_element()
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .child(toolbar)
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
    let (adds, dels) = total_stats(changes);
    let sel_res = changes
        .get(pane.selected_change_idx)
        .map(|c| c.resource.clone());
    let e_sc = cx.entity();
    let e_vo = cx.entity();
    let editor_st = pane.state.clone();
    let scope_open = pane.open_popover == Some(RightPopover::Scope);
    let vo_open = pane.open_popover == Some(RightPopover::ViewOpts);

    let open_btn = Button::new("rp-open-in-editor")
        .icon(IconName::FileText)
        .ghost()
        .xsmall()
        .tooltip("Open in Editor")
        .on_click(move |_, _, cx| {
            let res = sel_res.clone();
            editor_st.update(cx, |st, cx| {
                if let Some(r) = res {
                    st.enter_editor_review_for_file(r, cx);
                } else {
                    st.set_window_mode(WorkbenchWindowMode::Editor, cx);
                }
            });
        });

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
                .on_click(move |_, _, cx| {
                    e_sc.update(cx, |t, cx| {
                        t.open_popover = (!scope_open).then_some(RightPopover::Scope);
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
                        .child(format!("({count})")),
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
            count.saturating_sub(1),
            count,
            p,
            cx,
        ))
        .child(step_file_btn(
            "rp-next-file",
            IconName::ChevronDown,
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
                .child(div().text_color(p.success).child(format!("+{adds}")))
                .child(div().text_color(p.danger).child(format!("−{dels}"))),
        )
        .child(if expanded {
            open_btn.label("Open in Editor")
        } else {
            open_btn
        })
        .child(
            icon_btn(
                "rp-view-opts-btn",
                IconName::Settings2,
                14.0,
                if vo_open {
                    p.text_primary
                } else {
                    p.text_secondary
                },
                p.row_hover,
            )
            .when(vo_open, |d| d.bg(p.fill_soft))
            .on_click(move |_, _, cx| {
                e_vo.update(cx, |t, cx| {
                    t.open_popover = (!vo_open).then_some(RightPopover::ViewOpts);
                    cx.notify();
                });
            }),
        )
}

fn step_file_btn(
    id: &'static str,
    icon: IconName,
    delta: usize,
    count: usize,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Stateful<Div> {
    let ent = cx.entity();
    icon_btn(id, icon, 12.0, p.text_secondary, p.row_hover).on_click(move |_, _, cx| {
        if count > 0 {
            ent.update(cx, |t, cx| {
                t.selected_change_idx = (t.selected_change_idx + delta) % count;
                t.comment_line = None;
                cx.notify();
            });
        }
    })
}
