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
use sage_domain::repository::ProjectRepositoryStatus;
use sage_git::LocalBranchList;
use sage_workbench_store::PullRequestRecord;

use super::ComposerView;
use super::location_menus::popover_header;
use crate::popover::{popover_menu_row_shell, popover_surface};
use crate::state::{EditorRailTab, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, MenuScroll};

pub(super) struct BranchPopoverProps<'a> {
    pub active_project: Option<&'a ProjectSummary>,
    pub repositories: &'a ProjectRepositoryStatus,
    pub branch_list: Option<&'a LocalBranchList>,
    pub branch_loading: bool,
    pub branch_filter: &'a str,
    pub creating_branch: bool,
    pub prs: &'a [PullRequestRecord],
    pub slot_tag: &'a str,
}

pub(super) fn render_branch_popover(
    props: &BranchPopoverProps<'_>,
    filter_input: &Entity<InputState>,
    new_branch_input: &Entity<InputState>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = palette.row_hover;
    let slot_tag = props.slot_tag;
    let (ed_st, ed_c) = (state.clone(), composer.clone());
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

    if props.repositories.roots.is_empty() {
        pop = pop.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child("No Git repository detected."),
        );
    } else if let Some(primary) = props.repositories.roots.first() {
        let cur_branch = primary.branch.as_deref().unwrap_or("detached");
        let repo_label = resolve_repo_name(props.active_project, &primary.root_id);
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

        if props.branch_loading && props.branch_list.is_none() {
            list = list.child(div().px(px(8.0)).py(px(6.0)).child(
                crate::loading::render_list_skeleton("branch-menu-skeleton", 3, *palette, true),
            ));
        } else {
            let needle = props.branch_filter.trim().to_lowercase();
            let branches: Vec<String> = props
                .branch_list
                .map(|b| b.names.clone())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| vec![cur_branch.to_owned()]);
            let mut shown = 0usize;
            for (idx, bname) in branches.into_iter().enumerate() {
                if !needle.is_empty() && !bname.to_lowercase().contains(&needle) {
                    continue;
                }
                shown += 1;
                let is_cur = bname == cur_branch;
                let target_branch = bname.clone();
                let rid = root_id.clone();
                let comp = composer.clone();
                list =
                    list.child(
                        crate::popover::popover_menu_row_shell(
                            SharedString::from(format!("br-opt-{slot_tag}-{idx}")),
                            palette,
                        )
                        .menu_stop(bname.clone(), palette)
                        .when(is_cur, |d| d.bg(palette.row_selected))
                        .on_click(move |_, win, cx| {
                            if is_cur {
                                comp.update(cx, |c, cx| c.close_popover(win, cx));
                            } else {
                                comp.update(cx, |c, cx| {
                                    c.checkout_branch(rid.clone(), target_branch.clone(), win, cx);
                                });
                            }
                        })
                        .child(Icon::new(AssetIcon::GitBranch).size(px(13.0)).text_color(
                            if is_cur {
                                palette.text_primary
                            } else {
                                palette.text_muted
                            },
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.5))
                                .when(is_cur, |d| d.font_weight(FontWeight::MEDIUM))
                                .text_color(if is_cur {
                                    palette.text_primary
                                } else {
                                    palette.text_body
                                })
                                .child(bname),
                        )
                        .when(is_cur, |r| {
                            r.child(
                                Icon::new(IconName::Check)
                                    .size(px(13.0))
                                    .text_color(palette.accent),
                            )
                        }),
                    );
            }
            if shown == 0 {
                list = list.child(
                    div()
                        .px(px(8.0))
                        .py(px(6.0))
                        .text_size(px(11.5))
                        .text_color(palette.text_dim)
                        .child("No matching branches"),
                );
            }
        }
        pop = pop.child(list);

        // Inline Create branch
        if props.creating_branch {
            let create_c = composer.clone();
            let cancel_c = composer.clone();
            let rid = root_id;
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
                    .child(
                        div()
                            .id(SharedString::from(format!("br-create-ok-{slot_tag}")))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .bg(palette.accent)
                            .text_size(px(11.5))
                            .text_color(palette.text_inverse)
                            .cursor_pointer()
                            .menu_stop("Create", palette)
                            .on_click(move |_, win, cx| {
                                create_c.update(cx, |c, cx| {
                                    c.submit_create_branch(rid.clone(), win, cx);
                                });
                            })
                            .child("Create"),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("br-create-no-{slot_tag}")))
                            .px(px(5.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .menu_stop("Cancel", palette)
                            .on_click(move |_, _, cx| {
                                cancel_c.update(cx, |c, cx| {
                                    c.creating_branch = false;
                                    cx.notify();
                                });
                            })
                            .child(
                                Icon::new(IconName::Close)
                                    .size(px(12.0))
                                    .text_color(palette.text_muted),
                            ),
                    ),
            );
        } else {
            let start_c = composer.clone();
            pop = pop.child(
                popover_menu_row_shell(SharedString::from(format!("br-new-{slot_tag}")), palette)
                    .menu_stop("Create new branch", palette)
                    .on_click(move |_, win, cx| {
                        start_c.update(cx, |c, cx| c.begin_create_branch(win, cx));
                    })
                    .child(
                        Icon::new(IconName::Plus)
                            .size(px(13.0))
                            .text_color(palette.text_muted),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(palette.text_body)
                            .child("Create new branch…"),
                    ),
            );
        }
    }

    if let Some(pr) = props.prs.first() {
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
            popover_menu_row_shell(
                SharedString::from(format!("br-open-git-{slot_tag}")),
                palette,
            )
            .menu_stop("Open Source Control in Editor", palette)
            .on_click(move |_, _, cx| {
                ed_c.update(cx, |c, cx| c.close_popover_silent(cx));
                ed_st.update(cx, |s, cx| {
                    s.editor_rail_tab = EditorRailTab::Git;
                    s.set_window_mode(WorkbenchWindowMode::Editor, cx);
                });
            })
            .child(
                Icon::new(AssetIcon::FileDiff)
                    .size(px(13.0))
                    .text_color(palette.text_muted),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette.text_body)
                    .child("Open Source Control in Editor"),
            ),
        )
        .into_any_element()
}

fn branch_input_box(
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
