//! Scope and diff view-options popovers for the Agent right-pane `Changes` view (`R02`, `R03`).

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};

use crate::runtime::MAX_GIT_CHANGES;
use crate::state::{WorkbenchState, chat_edited_files};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::changes::ChangeScope;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RightPopover {
    Scope,
    ViewOpts,
}

pub(super) fn render_popover(
    pane: &AgentRightPane,
    kind: RightPopover,
    s: &WorkbenchState,
    active_count: usize,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    match kind {
        RightPopover::Scope => render_scope_popover(pane, s, active_count, p, cx),
        RightPopover::ViewOpts => render_view_opts_popover(pane, s.right_pane_expanded, p, cx),
    }
}

fn render_scope_popover(
    pane: &AgentRightPane,
    s: &WorkbenchState,
    active_count: usize,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let mut menu = popover_card("rp-scope-popover", 200.0, p).left(px(8.0));
    for (scope, count) in scope_counts(s, pane.scope, active_count) {
        let on = pane.scope == scope;
        let ent = cx.entity();
        menu = menu.child(
            menu_row(SharedString::from(format!("rp-scope-{scope:?}")), p)
                .when(on, |d| d.bg(p.fill_soft))
                .on_click(move |_, _, cx| {
                    ent.update(cx, |t, cx| {
                        t.scope = scope;
                        t.selected_change_idx = 0;
                        t.clear_diff_cache();
                        t.comment_line = None;
                        t.open_popover = None;
                        let needs_git =
                            matches!(scope, ChangeScope::Unstaged | ChangeScope::Staged)
                                && t.state.read(cx).repositories.roots.is_empty();
                        if needs_git {
                            t.refresh_changes(cx);
                        } else {
                            cx.notify();
                        }
                    });
                })
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .text_color(p.text_body)
                        .child(scope.label()),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child(count.to_string()),
                )
                .child(div().w(px(14.0)).flex().items_center().when(on, |d| {
                    d.child(
                        Icon::new(IconName::Check)
                            .size(px(13.0))
                            .text_color(p.accent),
                    )
                })),
        );
    }
    menu.into_any_element()
}

fn render_view_opts_popover(
    pane: &AgentRightPane,
    expanded: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let split = pane.effective_split(expanded);
    let e_uni = cx.entity();
    let e_spl = cx.entity();
    let e_lst = cx.entity();
    let e_ref = cx.entity();
    popover_card("rp-view-opts-popover", 210.0, p)
        .right(px(8.0))
        .child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_muted)
                .child("Diff style"),
        )
        .child(
            check_row("rp-vo-unified", "Unified", !split, p).on_click(move |_, _, cx| {
                e_uni.update(cx, |t, cx| {
                    t.split_diff_override = Some(false);
                    t.open_popover = None;
                    cx.notify();
                });
            }),
        )
        .child(
            check_row("rp-vo-split", "Split", split, p).on_click(move |_, _, cx| {
                e_spl.update(cx, |t, cx| {
                    t.split_diff_override = Some(true);
                    t.open_popover = None;
                    cx.notify();
                });
            }),
        )
        .child(div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(p.hairline))
        .child(
            menu_row("rp-vo-file-list", p)
                .on_click(move |_, _, cx| {
                    e_lst.update(cx, |t, cx| {
                        t.show_file_list = !t.show_file_list;
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .text_color(p.text_body)
                        .child("Show file list"),
                )
                .child(
                    div()
                        .w(px(26.0))
                        .h(px(15.0))
                        .rounded_full()
                        .p(px(2.0))
                        .flex()
                        .items_center()
                        .bg(if pane.show_file_list {
                            p.accent
                        } else {
                            p.fill_soft
                        })
                        .when(pane.show_file_list, |d| d.justify_end())
                        .child(div().size(px(11.0)).rounded_full().bg(p.text_inverse)),
                ),
        )
        .child(
            menu_row("rp-vo-refresh", p)
                .on_click(move |_, _, cx| e_ref.update(cx, |t, cx| t.refresh_changes(cx)))
                .child(
                    Icon::new(IconName::RefreshCw)
                        .size(px(12.0))
                        .text_color(p.text_secondary),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .text_color(p.text_body)
                        .child("Refresh changes"),
                ),
        )
        .into_any_element()
}

fn scope_counts(
    s: &WorkbenchState,
    active_scope: ChangeScope,
    active_count: usize,
) -> [(ChangeScope, usize); 4] {
    let mut unstaged = 0usize;
    let mut staged = 0usize;
    for change in s.repositories.roots.iter().flat_map(|r| r.changes.iter()) {
        if !change.worktree_status.trim().is_empty() {
            unstaged += 1;
        }
        if !matches!(change.index_status.trim(), "" | "?") {
            staged += 1;
        }
    }
    let chat_count = |last_turn_only: bool| {
        let Some(pid) = s.active_project.as_ref().map(|p| p.id.as_str()) else {
            return 0;
        };
        let Some(loaded) = s
            .active_chat_id
            .as_deref()
            .and_then(|id| s.chat_pages.get(id))
        else {
            return 0;
        };
        chat_edited_files(pid, loaded, last_turn_only, &[])
            .len()
            .min(MAX_GIT_CHANGES)
    };
    let this_turn = if active_scope == ChangeScope::ThisTurn {
        active_count
    } else {
        chat_count(true)
    };
    let this_chat = if active_scope == ChangeScope::ThisChat {
        active_count
    } else {
        chat_count(false)
    };
    [
        (ChangeScope::ThisTurn, this_turn),
        (ChangeScope::ThisChat, this_chat),
        (ChangeScope::Unstaged, unstaged.min(MAX_GIT_CHANGES)),
        (ChangeScope::Staged, staged.min(MAX_GIT_CHANGES)),
    ]
}

fn popover_card(id: &'static str, w: f32, p: &SagePalette) -> Stateful<Div> {
    v_flex()
        .id(id)
        .occlude()
        .absolute()
        .top(px(82.0))
        .w(px(w))
        .p(px(4.0))
        .rounded(px(10.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .shadow_lg()
}

fn menu_row(id: impl Into<ElementId>, p: &SagePalette) -> Stateful<Div> {
    let hover = p.row_hover;
    h_flex()
        .id(id)
        .h(px(30.0))
        .px(px(8.0))
        .gap(px(8.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(move |h| h.bg(hover))
}

fn check_row(id: &'static str, label: &'static str, on: bool, p: &SagePalette) -> Stateful<Div> {
    menu_row(id, p)
        .child(
            div()
                .flex_1()
                .text_size(px(12.5))
                .text_color(p.text_body)
                .child(label),
        )
        .when(on, |d| {
            d.child(
                Icon::new(IconName::Check)
                    .size(px(13.0))
                    .text_color(p.accent),
            )
        })
}
