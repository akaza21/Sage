//! Heading of the Changes section with its buttons, the notice about cut lists, and Discard All.

use gpui::{AnyElement, Context, Div, SharedString, Window, div, prelude::*, px};
use gpui_component::{Disableable as _, Icon, IconName, Selectable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::repository::RootRepositoryStatus;

use crate::popover::bounds_tracker;
use crate::runtime::MAX_GIT_CHANGES;
use crate::theme::SagePalette;

use super::git_rules::can_start_commit;
use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_menus::{render_more_menu, render_recent_commits};
use super::rail_git_tree::{ScmViewMode, truncated_cap_banner_text};
use super::rail_rows::pane_header;
use crate::ui::{first_click, panel_icon_button};

pub(super) fn render_changes_header(
    git: &GitRailState,
    roots: &[RootRepositoryStatus],
    view_mode: ScmViewMode,
    palette: SagePalette,
    window: &mut Window,
    cx: &mut Context<EditorRail>,
) -> Div {
    let (view_icon, view_label) = if view_mode == ScmViewMode::Tree {
        (AssetIcon::List, "View as List")
    } else {
        (AssetIcon::ListTree, "View as Tree")
    };
    let open = git.changes_open;
    let button = |id: &'static str, icon: AssetIcon, label| {
        panel_icon_button(id, icon, label).debug_selector(move || id.to_owned())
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
            panel_icon_button("scm-commit-header", IconName::Check, "Commit")
                .disabled(git.busy || !can_start_commit(root))
                .on_click(first_click(cx.listener(move |rail, _, window, cx| {
                    rail.git
                        .start_commit(&rail.state, &root_id, None, window, cx);
                })))
        }))
        .child(
            button("scm-refresh", AssetIcon::RefreshCw, "Refresh")
                .on_click(cx.listener(|rail, _, _, cx| rail.git.refresh_status(&rail.state, cx))),
        )
        .children(only_root.map(|root| render_more_button(git, root, palette, window, cx)));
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
    window: &mut Window,
    cx: &mut Context<EditorRail>,
) -> Div {
    let root_id = root.root_id.clone();
    let shows = |shown: &Option<String>| shown.as_ref() == Some(&root_id);
    let (open, shows_commits) = (shows(&git.more_menu_root), shows(&git.recent_commits_root));
    let bounds = git.commit_boxes.get(&root_id);
    let bounds = bounds.map(|commit_box| bounds_tracker(commit_box.more_button_bounds.clone()));
    let id = SharedString::from(format!("scm-more-{root_id}"));
    let selector = format!("scm-more-button-{root_id}");
    div()
        .relative()
        .children(bounds)
        .child(
            panel_icon_button(id, IconName::Ellipsis, "More Actions…")
                .debug_selector(move || selector)
                .on_click(cx.listener(move |rail, _, window, cx| {
                    cx.stop_propagation();
                    rail.git.toggle_more_menu(root_id.clone(), window, cx);
                })),
        )
        .when(open, |button| {
            button.children(render_more_menu(git, root, palette, window, cx))
        })
        .when(shows_commits, |button| {
            button.child(render_recent_commits(&git.commits_focus, root, palette, cx))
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
