//! Interactive Repository & Branch switcher popover (real repo folder name, searchable local
//! branches via `sage-git`, one-click checkout, inline Create branch, and Editor Git link).

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::project::ProjectSummary;

use super::ComposerView;
use super::location_menus::popover_header;
use super::popovers::{ActivePopoverCtx, empty_hint};
use crate::popover::popover_surface;
use crate::state::EditorRailTab;
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, MenuRow, MenuScroll, ghost_icon_button, picks};

pub(super) fn render_branch_popover(
    ctx: &ActivePopoverCtx<'_>,
    filter_input: &Entity<InputState>,
    new_branch_input: &Entity<InputState>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let slot_tag = ctx.slot_tag;
    let mut pop = popover_surface(palette)
        .debug_selector(move || format!("br-popover-{slot_tag}"))
        .w(px(304.0))
        .max_w_full()
        .gap(px(3.0))
        .child(popover_header(
            "Repository & branch",
            format!("br-close-{slot_tag}"),
            palette,
            composer,
        ));

    if ctx.repositories.roots.is_empty() {
        pop = pop.child(empty_hint("No Git repository detected.", palette));
    } else if let Some(primary) = ctx.repositories.roots.first() {
        let cur_branch = primary.branch.as_deref().unwrap_or("detached");
        let repo_label = resolve_repo_name(ctx.active_project, &primary.root_id);
        let root_id = primary.root_id.clone();

        pop = pop.child(
            h_flex()
                .debug_selector(move || format!("br-repo-row-{slot_tag}"))
                .px(px(8.0))
                .py(px(5.0))
                .gap(px(6.0))
                .items_center()
                .rounded(px(8.0))
                .bg(palette.row_hover.opacity(0.5))
                .child(
                    Icon::new(AssetIcon::Folder)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .debug_selector(move || format!("br-repo-label-{slot_tag}"))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_primary)
                        .child(repo_label),
                ),
        );

        pop = pop.child(branch_input_box(filter_input, true, true, palette));

        let mut list = MenuScroll::new(format!("br-list-{slot_tag}"), px(210.0));

        if ctx.branch_loading && ctx.branch_list.is_none() {
            let rows =
                crate::loading::render_list_skeleton("branch-menu-skeleton", 3, *palette, true);
            list = list.child(div().px(px(8.0)).py(px(6.0)).child(rows));
        } else {
            let needle = ctx.branch_filter.trim().to_lowercase();
            let known = ctx.branch_list.map(|list| list.names.clone());
            let branches = known
                .filter(|names| !names.is_empty())
                .unwrap_or_else(|| vec![cur_branch.to_owned()]);
            let rows: Vec<_> = branches
                .into_iter()
                .enumerate()
                .filter(|(_, name)| name.to_lowercase().contains(&needle))
                .map(|(idx, name)| {
                    let is_cur = name == cur_branch;
                    let (root_id, target) = (root_id.clone(), name.clone());
                    MenuRow::new(format!("br-opt-{slot_tag}-{idx}"), name)
                        .icon(AssetIcon::GitBranch)
                        .checked(is_cur)
                        .when(is_cur, |row| row.color(palette.text_primary))
                        .on_pick(palette, composer, move |c, window, cx| {
                            if is_cur {
                                c.close_popover(window, cx);
                            } else {
                                c.checkout_branch(root_id.clone(), target.clone(), window, cx);
                            }
                        })
                        .keyboard_stop(palette)
                        .when(is_cur, |row| {
                            row.bg(palette.row_selected).font_weight(FontWeight::MEDIUM)
                        })
                })
                .collect();
            let none = rows
                .is_empty()
                .then(|| empty_hint("No matching branches", palette).text_color(palette.text_dim));
            list = list.children(rows).children(none);
        }
        pop = pop.child(list);

        if ctx.creating_branch {
            let create = div()
                .id(SharedString::from(format!("br-create-ok-{slot_tag}")))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(palette.accent)
                .text_size(px(11.5))
                .text_color(palette.text_inverse)
                .cursor_pointer()
                .menu_stop("Create", palette)
                .on_click(picks(composer, move |c, window, cx| {
                    c.submit_create_branch(root_id.clone(), window, cx);
                }))
                .child("Create");
            let cancel = ghost_icon_button(
                format!("br-create-no-{slot_tag}"),
                IconName::Close,
                "Cancel the new branch",
            )
            .on_click(picks(composer, |c, _, cx| {
                c.creating_branch = false;
                cx.notify();
            }));
            pop = pop.child(
                h_flex()
                    .pt(px(6.0))
                    .gap(px(6.0))
                    .items_center()
                    .border_t_1()
                    .border_color(palette.hairline)
                    .child(div().flex_1().min_w_0().child(branch_input_box(
                        new_branch_input,
                        false,
                        false,
                        palette,
                    )))
                    .child(create)
                    .child(cancel),
            );
        } else {
            pop = pop.child(
                MenuRow::new(format!("br-new-{slot_tag}"), "Create new branch…")
                    .icon(IconName::Plus)
                    .on_pick(palette, composer, ComposerView::begin_create_branch)
                    .keyboard_stop(palette),
            );
        }
    }

    if let Some(pr) = ctx.chat_prs.first() {
        pop = pop.child(
            h_flex()
                .mt(px(2.0))
                .px(px(8.0))
                .h(px(28.0))
                .gap(px(6.0))
                .items_center()
                .border_t_1()
                .border_color(palette.hairline)
                .child(
                    Icon::new(AssetIcon::GitPullRequest)
                        .size(px(13.0))
                        .text_color(palette.success),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .child(match pr.title.as_deref() {
                            Some(t) if !t.is_empty() => format!("PR #{} · {t}", pr.number),
                            _ => format!("PR #{}", pr.number),
                        }),
                ),
        );
    }

    pop.child(crate::ui::menu_separator(palette))
        .child(
            MenuRow::new(
                format!("br-open-git-{slot_tag}"),
                "Open Source Control in Editor",
            )
            .icon(AssetIcon::FileDiff)
            .on_pick(palette, composer, |c, _, cx| {
                c.close_popover_silent(cx);
                c.state.update(cx, |s, cx| {
                    s.editor_rail_tab = EditorRailTab::Git;
                    s.set_window_mode(WorkbenchWindowMode::Editor, cx);
                });
            })
            .keyboard_stop(palette),
        )
        .into_any_element()
}

pub(super) fn branch_input_box(
    input: &Entity<InputState>,
    with_search_icon: bool,
    cleanable: bool,
    palette: &SagePalette,
) -> AnyElement {
    h_flex()
        .h(px(34.0))
        .px(px(10.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(8.0))
        .bg(palette.composer)
        .border_1()
        .border_color(palette.hairline_strong)
        .when(with_search_icon, |r| {
            r.child(
                Icon::new(IconName::Search)
                    .size(px(14.0))
                    .flex_shrink_0()
                    .text_color(palette.text_muted),
            )
        })
        .child(
            div().flex_1().min_w_0().child(
                Input::new(input)
                    .small()
                    .appearance(false)
                    .bordered(false)
                    .cleanable(cleanable)
                    .text_size(px(13.0))
                    .p_0(),
            ),
        )
        .into_any_element()
}

fn resolve_repo_name(active_project: Option<&ProjectSummary>, root_id: &str) -> String {
    if let Some(proj) = active_project {
        if let Some(root) = proj.roots.iter().find(|r| r.id == root_id)
            && !root.name.trim().is_empty()
        {
            return root.name.clone();
        }
        if !proj.name.trim().is_empty() {
            return proj.name.clone();
        }
    }
    "Repository".to_owned()
}
