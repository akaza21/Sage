//! Scope and diff view-options popovers for the Agent right-pane `Changes` view (`R02`, `R03`).

use gpui::{
    AnyElement, Context, Div, FontWeight, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::*, px,
};
use gpui_component::{IconName, h_flex, v_flex};

use crate::popover::{closing, popover_menu_row_shell, popover_surface, render_anchored_popover};
use crate::theme::{MONO_FONT_FAMILY, SagePalette, ui_px};

use super::AgentRightPane;
use super::artifact_model::{ArtifactComment, CommentSide};
use super::header_model::{ChangeScope, collect_changes};
use crate::ui::{
    MenuRow, ghost_icon_button, menu_caption, menu_separator, menu_width, switch_track,
    tinted_icon, words,
};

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
    let place = div().absolute().top(px(82.0));
    let (card, anchor) = match kind {
        RightPopover::Scope => (
            render_scope_popover(pane, active_count, p, cx),
            place.left(px(8.0)),
        ),
        RightPopover::ViewOpts => (render_view_opts_popover(pane, p, cx), place.right(px(8.0))),
    };
    render_anchored_popover(
        right_popover_id(kind),
        anchor,
        card,
        closing(&cx.entity(), |pane| pane.open_popover.take().is_some()),
        cx,
    )
}

fn render_scope_popover(
    pane: &AgentRightPane,
    active_count: usize,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let state = pane.state.read(cx);
    let rows = ChangeScope::ALL.map(|scope| {
        let on = pane.scope == scope;
        let count = if on {
            active_count
        } else {
            collect_changes(state, scope).len()
        };
        let check = on.then(|| tinted_icon(IconName::Check, 13.0, p.accent));
        popover_menu_row_shell(SharedString::from(format!("rp-scope-{scope:?}")), p)
            .when(on, |d| d.bg(p.fill_soft))
            .on_click(cx.listener(move |pane, _, _, cx| pane.choose_scope(scope, cx)))
            .child(words(12.5, p.text_body, scope.label()).flex_1())
            .child(words(12.0, p.text_muted, count.to_string()))
            .child(h_flex().w(px(14.0)).children(check))
    });
    popover_surface(p)
        .w(px(menu_width(200.0)))
        .p(px(4.0))
        .children(rows)
        .into_any_element()
}

impl AgentRightPane {
    fn choose_scope(&mut self, scope: ChangeScope, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, _| state.right_pane_diff_turn_id = None);
        self.scope = scope;
        self.selected_change_idx = 0;
        self.reveal_change(None);
        self.clear_diff_cache();
        self.diff_surface.reset_interaction();
        self.open_popover = None;
        let reads_git = matches!(scope, ChangeScope::Unstaged | ChangeScope::Staged);
        if reads_git && self.state.read(cx).repositories.roots.is_empty() {
            self.refresh_changes(cx);
        }
        cx.notify();
    }
}

fn render_view_opts_popover(
    pane: &AgentRightPane,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let split = pane.effective_split(pane.state.read(cx).right_pane_expanded);
    let view = cx.entity();
    let style = |id, label, is_split: bool| {
        MenuRow::new(id, label)
            .checked(split == is_split)
            .on_pick(p, &view, move |t, _, cx| {
                t.split_diff_override = Some(is_split);
                t.diff_surface.reset_interaction();
                t.open_popover = None;
                cx.notify();
            })
    };
    popover_surface(p)
        .w(px(menu_width(210.0)))
        .p(px(4.0))
        .child(menu_caption("Diff style", p))
        .child(style("rp-vo-unified", "Unified", false))
        .child(style("rp-vo-split", "Split", true))
        .child(menu_separator(p))
        .child(
            MenuRow::new("rp-vo-file-list", "Show file list")
                .on_pick(p, &view, |t, _, cx| {
                    t.show_file_list = !t.show_file_list;
                    t.reveal_change(None);
                    cx.notify();
                })
                .child(switch_track(
                    "rp-vo-file-list-switch",
                    pane.show_file_list,
                    *p,
                )),
        )
        .child(
            MenuRow::new("rp-vo-refresh", "Refresh changes")
                .icon(IconName::RefreshCw)
                .on_pick(p, &view, |t, _, cx| t.refresh_changes(cx)),
        )
        .into_any_element()
}

pub(super) fn pill_badge(label: String, p: &SagePalette) -> Div {
    words(10.0, p.accent_text, label)
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .bg(p.accent_surface)
        .font_weight(FontWeight::SEMIBOLD)
        .flex_shrink_0()
}

pub(super) fn render_comment_refs(
    comments: &[&ArtifactComment],
    id_prefix: &'static str,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let rows = comments.iter().map(|comment| {
        let id = comment.id;
        let badge = match comment.side {
            CommentSide::Old => format!("-L{}", comment.line),
            CommentSide::New => format!("L{}", comment.line),
        };
        let quote = (!comment.quote.is_empty()).then(|| {
            words(10.5, p.text_dim, comment.quote.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(MONO_FONT_FAMILY)
        });
        let meta = h_flex()
            .flex_1()
            .min_w_0()
            .gap(px(6.0))
            .child(pill_badge(badge, p))
            .children(quote);
        let remove_id = SharedString::from(format!("rp-art-rm-{id_prefix}-{id}"));
        let remove = ghost_icon_button(remove_id, IconName::Close, "Remove comment")
            .on_click(cx.listener(move |pane, _, _, cx| pane.remove_artifact_comment(id, cx)));
        let body = div().text_size(ui_px(12.0)).text_color(p.text_primary);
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
                    .justify_between()
                    .gap(px(6.0))
                    .child(meta)
                    .child(remove),
            )
            .child(body.child(comment.body.clone()))
    });
    v_flex()
        .w_full()
        .gap(px(5.0))
        .children(rows)
        .into_any_element()
}
