//! Interactive Repository & Branch switcher popover (real repo folder name, searchable local
//! branches via `sage-git`, one-click checkout, inline Create branch, and Editor Git link).

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::{IconName, Sizable as _, StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ComposerView;
use super::branch_ops::NewBranch;
use super::location_menus::popover_header;
use super::popovers::{ActivePopoverCtx, empty_hint};
use super::target::primary_git_root;
use sage_gpui_core::popover::popover_surface;
use sage_gpui_core::state::EditorRailTab;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    KeyboardStop as _, MenuRow, MenuScroll, Named as _, ghost_icon_button, menu_separator, picks,
    tinted_icon, words,
};

pub(super) fn render_branch_popover(
    ctx: &ActivePopoverCtx<'_>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let (view, slot_tag) = (ctx.view, ctx.slot_tag);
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

    let primary = primary_git_root(ctx.repositories);
    if let Some(primary) = primary {
        let cur_branch = primary.branch.as_deref().unwrap_or("detached");
        let repo_label = resolve_repo_name(ctx, &primary.root_id);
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
                .child(tinted_icon(AssetIcon::Folder, 13.0, palette.text_muted))
                .child(
                    words(12.0, palette.text_primary, repo_label)
                        .debug_selector(move || format!("br-repo-label-{slot_tag}"))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_medium(),
                ),
        );

        pop = pop.child(branch_input_box(
            &view.branch_filter_input,
            true,
            true,
            palette,
        ));

        let mut list = MenuScroll::new(format!("br-list-{slot_tag}"), px(210.0));

        if view.branch_loading && view.branch_list.is_none() {
            let rows = sage_gpui_core::loading::render_list_skeleton(
                "branch-menu-skeleton",
                3,
                *palette,
                true,
            );
            list = list.child(div().px(px(8.0)).py(px(6.0)).child(rows));
        } else {
            let needle = view
                .branch_filter_input
                .read(ctx.app)
                .value()
                .trim()
                .to_lowercase();
            let known = view.branch_list.as_ref().map(|list| list.names.clone());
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

        if view.new_branch == NewBranch::Closed {
            pop = pop.child(
                MenuRow::new(format!("br-new-{slot_tag}"), "Create new branch…")
                    .icon(IconName::Plus)
                    .on_pick(palette, composer, ComposerView::begin_create_branch)
                    .keyboard_stop(palette),
            );
        } else {
            let (label, problem) = match &view.new_branch {
                NewBranch::Typing { problem } => ("Create", problem.clone()),
                _ => ("Creating…", None),
            };
            let create = words(11.5, palette.text_inverse, label)
                .named(format!("br-create-ok-{slot_tag}"))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(palette.accent)
                .cursor_pointer()
                .menu_stop("Create", palette)
                .on_click(picks(composer, move |c, window, cx| {
                    c.submit_create_branch(root_id.clone(), window, cx);
                }));
            let cancel = ghost_icon_button(
                format!("br-create-no-{slot_tag}"),
                IconName::Close,
                "Cancel the new branch",
            )
            .on_click(picks(composer, |c, _, cx| {
                c.new_branch = NewBranch::Closed;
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
                        &view.new_branch_input,
                        false,
                        false,
                        palette,
                    )))
                    .child(create)
                    .child(cancel),
            );
            pop = pop.children(problem.map(|problem| {
                words(12.0, palette.danger, problem)
                    .debug_selector(move || format!("br-create-problem-{slot_tag}"))
                    .px(px(8.0))
            }));
        }
    } else {
        pop = pop.child(empty_hint("No Git repository detected.", palette));
    }

    let prs = ctx.state.chat_pull_requests.get(ctx.chat_key);
    if let Some(pr) = prs.and_then(|prs| prs.first()) {
        let name = match pr.title.as_deref() {
            Some(title) if !title.is_empty() => format!("PR #{} · {title}", pr.number),
            _ => format!("PR #{}", pr.number),
        };
        pop = pop.child(
            h_flex()
                .mt(px(2.0))
                .px(px(8.0))
                .h(px(28.0))
                .gap(px(6.0))
                .items_center()
                .border_t_1()
                .border_color(palette.hairline)
                .child(tinted_icon(
                    AssetIcon::GitPullRequest,
                    13.0,
                    palette.success,
                ))
                .child(
                    words(12.0, palette.text_body, name)
                        .flex_1()
                        .min_w_0()
                        .truncate(),
                ),
        );
    }

    pop.child(menu_separator(palette))
        .child(
            MenuRow::new(
                format!("br-open-git-{slot_tag}"),
                "Open Source Control in Editor",
            )
            .icon(AssetIcon::GitBranch)
            .on_pick(palette, composer, |c, _, cx| {
                c.close_popover_silent(cx);
                c.state.update(cx, |s, cx| {
                    s.open_source_control_in_editor_from_chat(EditorRailTab::Git, cx);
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
            r.child(tinted_icon(IconName::Search, 14.0, palette.text_muted).flex_shrink_0())
        })
        .child(
            div().flex_1().min_w_0().child(
                Input::new(input)
                    .small()
                    .appearance(false)
                    .bordered(false)
                    .cleanable(cleanable)
                    .text_size(ui_px(13.0))
                    .p_0(),
            ),
        )
        .into_any_element()
}

fn resolve_repo_name(ctx: &ActivePopoverCtx<'_>, root_id: &str) -> String {
    let project = ctx.state.active_project.as_ref();
    let project = project.filter(|open| ctx.project.is_some_and(|slot| slot.id == open.id));
    let root = project.and_then(|project| project.roots.iter().find(|root| root.id == root_id));
    let names = [
        root.map(|root| &root.name),
        project.map(|project| &project.name),
    ];
    let name = names
        .into_iter()
        .flatten()
        .find(|name| !name.trim().is_empty());
    name.map_or_else(|| "Repository".to_owned(), Clone::clone)
}
