//! Scope and diff view-options popovers for the Agent right-pane `Changes` view (`R02`, `R03`).

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use crate::popover::{
    popover_menu_row, popover_menu_row_shell, popover_surface, render_anchored_popover,
};
use crate::runtime::MAX_GIT_CHANGES;
use crate::state::{WorkbenchState, git_status_is_staged, git_status_is_unstaged};
use crate::theme::SagePalette;

use super::AgentRightPane;
use super::header_model::ChangeScope;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RightPopover {
    Scope,
    ViewOpts,
}

pub(super) fn right_popover_id(kind: RightPopover) -> &'static str {
    match kind {
        RightPopover::Scope => "rp-pop-Scope",
        RightPopover::ViewOpts => "rp-pop-ViewOpts",
    }
}

pub(super) fn render_popover(
    pane: &AgentRightPane,
    kind: RightPopover,
    active_count: usize,
    p: &SagePalette,
    cx: &mut Context<AgentRightPane>,
) -> AnyElement {
    let (counts, expanded) = {
        let s = pane.state.read(cx);
        (
            scope_counts(s, pane.scope, active_count),
            s.right_pane_expanded,
        )
    };
    let (card, anchor) = match kind {
        RightPopover::Scope => (
            render_scope_popover(pane, &counts, p, cx),
            div().absolute().top(px(82.0)).left(px(8.0)),
        ),
        RightPopover::ViewOpts => (
            render_view_opts_popover(pane, expanded, p, cx),
            div().absolute().top(px(82.0)).right(px(8.0)),
        ),
    };
    let dismiss_ent = cx.entity();
    render_anchored_popover(
        right_popover_id(kind),
        anchor,
        card,
        move |cx| {
            dismiss_ent.update(cx, |t, cx| {
                if t.open_popover.take().is_some() {
                    cx.notify();
                    true
                } else {
                    false
                }
            })
        },
        cx,
    )
}

fn render_scope_popover(
    pane: &AgentRightPane,
    counts: &[(ChangeScope, usize); 4],
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let mut menu = popover_surface(p).w(px(200.0)).p(px(4.0));
    for &(scope, count) in counts {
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
    popover_surface(p)
        .w(px(210.0))
        .p(px(4.0))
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
                    t.comment_line = None;
                    t.open_popover = None;
                    cx.notify();
                });
            }),
        )
        .child(
            check_row("rp-vo-split", "Split", split, p).on_click(move |_, _, cx| {
                e_spl.update(cx, |t, cx| {
                    t.split_diff_override = Some(true);
                    t.comment_line = None;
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
        if git_status_is_unstaged(&change.worktree_status) {
            unstaged += 1;
        }
        if git_status_is_staged(&change.index_status) {
            staged += 1;
        }
    }
    let chat_count = |last_turn_only: bool| {
        s.active_chat_edited_files(last_turn_only)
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

fn menu_row(id: impl Into<ElementId>, p: &SagePalette) -> Stateful<Div> {
    popover_menu_row_shell(id, p)
}

fn check_row(id: &'static str, label: &'static str, on: bool, p: &SagePalette) -> Stateful<Div> {
    popover_menu_row(id, None, label, on, p)
}

pub(super) fn pill_badge(label: String, p: &SagePalette) -> Div {
    div()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(p.accent_surface)
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.accent_text)
        .flex_shrink_0()
        .child(label)
}

pub(super) fn ghost_icon_btn(
    id: impl Into<ElementId>,
    icon: IconName,
    tip: &'static str,
) -> Button {
    Button::new(id)
        .xsmall()
        .ghost()
        .compact()
        .icon(icon)
        .tooltip(tip)
}

pub(super) fn render_comment_refs(
    comments: &[&super::artifact_model::ArtifactComment],
    id_prefix: &'static str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let mut stack = v_flex().w_full().gap(px(5.0));
    for c in comments {
        let cid = c.id;
        let badge =
            super::artifact_model::comment_badge_label(c.side, c.line, !c.quote.is_empty(), false);
        let meta = h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(6.0))
            .items_center()
            .child(pill_badge(badge, p))
            .when(!c.quote.is_empty(), |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(crate::theme::MONO_FONT_FAMILY)
                        .text_size(px(10.5))
                        .text_color(p.text_dim)
                        .child(c.quote.clone()),
                )
            });
        let rm = ghost_icon_btn(
            gpui::SharedString::from(format!("rp-art-rm-{id_prefix}-{cid}")),
            IconName::Close,
            "Remove comment",
        )
        .on_click(cx.listener(move |t, _, _, cx| t.remove_artifact_comment(cid, cx)));
        stack = stack.child(
            v_flex()
                .w_full()
                .p(px(8.0))
                .gap(px(4.0))
                .rounded(px(7.0))
                .bg(p.subcard)
                .border_1()
                .border_color(p.hairline_strong)
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(meta)
                        .child(rm),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(p.text_primary)
                        .child(c.body.clone()),
                ),
        );
    }
    stack.into_any_element()
}
