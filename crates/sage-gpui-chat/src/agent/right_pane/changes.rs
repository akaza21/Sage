//! Changes lens toolbar, strictly chat-scoped change collection, and layout (`R01–R03`).

use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::FileChange;

use crate::agent::widgets::open_in_editor_button;
use sage_gpui_core::editor_shared::rail_git_tree::{
    format_right_pane_changes_count, is_root_truncated,
};
use sage_gpui_core::loading::render_list_skeleton;
use sage_gpui_core::popover::PopoverDismissRegistry;
use sage_gpui_core::runtime::MAX_GIT_CHANGES;
use sage_gpui_core::theme::SagePalette;

use super::change_list::render_change_list;
use super::diff_view::render_diff_panel;
use super::file_list::render_file_list;
use super::header_model::{ChangeScope, collect_changes};
use super::popovers::{RightPopover, right_popover_id};
use super::{AgentRightPane, empty_state};
use sage_gpui_core::ui::{change_counts, icon_button, tinted_icon, words};

impl AgentRightPane {
    pub(super) fn toggle_popover(
        &mut self,
        kind: RightPopover,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let is_open = self.open_popover == Some(kind);
        let id = right_popover_id(kind);
        let opens = PopoverDismissRegistry::should_open_on_toggle(id, is_open, window, cx);
        self.open_popover = opens.then_some(kind);
        cx.notify();
    }

    pub(super) fn sync_changes(
        &mut self,
        expanded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Rc<[FileChange]> {
        apply_pending_diff_focus(self, cx);
        let changes = collect_changes(self.state.read(cx), self.scope);
        self.sync_active_diff(&changes, expanded, window, cx);
        self.sync_diff_prepared(expanded, cx);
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
    let shown = (!prioritize_turn).then_some(pane.scope);
    for scope in shown.into_iter().chain(ChangeScope::ALL) {
        let list = collect_changes(s, scope);
        if let Some(idx) = list.iter().position(|change| change.resource == target) {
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
        empty_state(AssetIcon::FileDiff, pane.scope.empty_message(), p)
            .child(
                Button::new("rp-empty-refresh")
                    .icon(IconName::RefreshCw)
                    .label("Refresh")
                    .xsmall()
                    .ghost()
                    .on_click(cx.listener(|pane, _, _, cx| pane.refresh_changes(cx))),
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
    let is_truncated = {
        let st = pane.state.read(cx);
        match pane.scope {
            ChangeScope::Unstaged | ChangeScope::Staged => {
                st.repositories.truncated
                    || st.repositories.roots.iter().any(is_root_truncated)
                    || count >= MAX_GIT_CHANGES
            }
            ChangeScope::ThisTurn => st.right_pane_this_turn().1.len() > MAX_GIT_CHANGES,
            ChangeScope::ThisChat => st.active_chat_edited_files(false).len() > MAX_GIT_CHANGES,
        }
    };
    let count_label = format_right_pane_changes_count(count, MAX_GIT_CHANGES, is_truncated);
    let (adds, dels) = total_stats(changes);
    let selected = changes.get(pane.selected_change_idx);
    let open_btn = open_in_editor_button(
        "rp-open-in-editor",
        selected.map(|change| change.resource.clone()),
        pane.state.clone(),
    );
    let scope_open = pane.open_popover == Some(RightPopover::Scope);
    let options_open = pane.open_popover == Some(RightPopover::ViewOpts);
    let gear = tinted_icon(
        IconName::Settings2,
        14.0,
        if options_open {
            p.text_primary
        } else {
            p.text_secondary
        },
    );
    h_flex()
        .h(px(40.0))
        .flex_shrink_0()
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
                .on_click(cx.listener(|pane, _, window, cx| {
                    pane.toggle_popover(RightPopover::Scope, window, cx);
                }))
                .child(
                    words(12.5, p.text_primary, pane.scope.label())
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(words(12.0, p.text_muted, count_label))
                .child(tinted_icon(IconName::ChevronDown, 11.0, p.text_secondary)),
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
        .child(change_counts(adds, dels, p).mr(px(4.0)))
        .child(if expanded {
            open_btn.label("Open in Editor")
        } else {
            open_btn
        })
        .child(
            icon_button("rp-view-opts-btn", gear, "View options")
                .hover(|h| h.bg(p.row_hover))
                .when(options_open, |d| d.bg(p.fill_soft))
                .on_click(cx.listener(|pane, _, window, cx| {
                    pane.toggle_popover(RightPopover::ViewOpts, window, cx);
                })),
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
    let icon = tinted_icon(icon, 12.0, p.text_secondary);
    icon_button(id, icon, label)
        .debug_selector(move || id.into())
        .hover(|h| h.bg(p.row_hover))
        .on_click(cx.listener(move |pane, _, _, cx| {
            if count > 0 {
                pane.open_change((pane.selected_change_idx + delta) % count, None, cx);
            }
        }))
}
