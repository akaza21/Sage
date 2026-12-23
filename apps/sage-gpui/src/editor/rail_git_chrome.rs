//! Heading of the Changes section with its buttons, the notice about cut lists, and Discard All.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{
    Disableable as _, Icon, IconName, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::RootRepositoryStatus;

use crate::runtime::MAX_GIT_CHANGES;
use crate::theme::SagePalette;

use super::git_rules::can_start_commit;
use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_menus::render_more_drawer;
use super::rail_git_tree::{ScmViewMode, truncated_cap_banner_text};
use super::rail_rows::pane_header;
use crate::ui::ghost_icon_button;

pub(super) fn render_changes_header(
    git: &GitRailState,
    roots: &[RootRepositoryStatus],
    view_mode: ScmViewMode,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> Div {
    let (view_icon, view_label) = if view_mode == ScmViewMode::Tree {
        (AssetIcon::List, "View as List")
    } else {
        (AssetIcon::ListTree, "View as Tree")
    };
    let open = git.changes_open;
    let button = |id: &'static str, icon: AssetIcon, label| {
        ghost_icon_button(id, icon, label).debug_selector(move || id.to_owned())
    };
    let only_root = match roots {
        [root] if root.state == "repository" => Some(root),
        _ => None,
    };
    let actions = h_flex()
        .gap_0p5()
        .child(
            button("scm-filter", AssetIcon::ListFilter, "Filter Changes")
                .selected(git.filter_open)
                .on_click(cx.listener(|rail, _, window, cx| {
                    rail.git.toggle_filter(window, cx);
                })),
        )
        .child(
            button("scm-view", view_icon, view_label).on_click(cx.listener(
                move |rail, _, _, cx| {
                    rail.git.toggle_view_mode(view_mode, cx);
                },
            )),
        )
        .children(only_root.map(|root| {
            let root_id = root.root_id.clone();
            ghost_icon_button("scm-commit-header", IconName::Check, "Commit")
                .disabled(git.busy || !can_start_commit(root))
                .on_click(cx.listener(move |rail, _, window, cx| {
                    rail.git.start_commit(&rail.state, &root_id, window, cx);
                }))
        }))
        .child(
            button("scm-refresh", AssetIcon::RefreshCw, "Refresh")
                .on_click(cx.listener(|rail, _, _, cx| rail.git.refresh_status(&rail.state, cx))),
        )
        .children(only_root.map(|root| render_more_button(git, root, palette, cx)));
    h_flex()
        .pr_1()
        .flex_shrink_0()
        .child(
            pane_header("rail-pane-changes", "Changes", open, palette)
                .flex_1()
                .min_w_0()
                .on_click(cx.listener(|rail, _, _, cx| {
                    rail.git.changes_open = !rail.git.changes_open;
                    cx.notify();
                })),
        )
        .when(open && !roots.is_empty(), |header| header.child(actions))
}

pub(super) fn render_more_button(
    git: &GitRailState,
    root: &RootRepositoryStatus,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> Div {
    let root_id = root.root_id.clone();
    let open = git.more_menu_root.as_ref() == Some(&root_id);
    let id = SharedString::from(format!("scm-more-{root_id}"));
    div()
        .relative()
        .child(
            ghost_icon_button(id, IconName::Ellipsis, "More Actions…").on_click(cx.listener(
                move |rail, _, window, cx| {
                    cx.stop_propagation();
                    rail.git.toggle_more_menu(root_id.clone(), window, cx);
                },
            )),
        )
        .when(open, |button| {
            button.child(render_more_drawer(git, root, palette, cx))
        })
}

pub(super) fn render_truncated_cap_strip(p: SagePalette) -> AnyElement {
    h_flex()
        .mx_2()
        .mb_1p5()
        .px_2()
        .py_1()
        .gap_1p5()
        .items_center()
        .rounded(px(6.0))
        .bg(p.subcard)
        .border_1()
        .border_color(p.hairline)
        .child(
            Icon::new(IconName::Info)
                .size(px(12.0))
                .flex_shrink_0()
                .text_color(p.warning),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .child(truncated_cap_banner_text(MAX_GIT_CHANGES)),
        )
        .into_any_element()
}

pub(super) fn render_discard_all_confirm(
    git: &GitRailState,
    root_idx: usize,
    rid: String,
    p: SagePalette,
    cx: &mut Context<EditorRail>,
) -> AnyElement {
    v_flex()
        .mx_2()
        .mb_1p5()
        .p_2()
        .gap_1()
        .rounded(px(6.0))
        .bg(p.danger_surface)
        .border_1()
        .border_color(p.danger)
        .child(
            div().text_xs().text_color(p.text_primary).child(
                "Discard the changes in all tracked files? Staged changes and new files stay.",
            ),
        )
        .child(
            h_flex()
                .gap_1()
                .child(
                    Button::new(("scm-disc-all-ok", root_idx))
                        .xsmall()
                        .danger()
                        .disabled(git.busy)
                        .label("Discard All")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.git
                                .discard_all_safe_in_root(&this.state, rid.clone(), cx);
                        })),
                )
                .child(
                    Button::new(("scm-disc-all-no", root_idx))
                        .xsmall()
                        .ghost()
                        .label("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.git.confirm_discard_all_root = None;
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}
