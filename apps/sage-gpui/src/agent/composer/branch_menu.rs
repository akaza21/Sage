//! Interactive Repository & Branch switcher popover (real repo folder name, searchable local
//! branches via `sage-git`, one-click checkout, inline Create branch, and Editor Git link).

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::project::ProjectSummary;
use sage_domain::repository::ProjectRepositoryStatus;
use sage_git::LocalBranchList;
use sage_workbench_store::ChatPullRequest;

use super::ComposerView;
use super::location_menus::popover_header;
use crate::editor::rail_git_tree::{format_branch_changed_label, is_root_truncated};
use crate::popover::popover_surface;
use crate::runtime::MAX_GIT_CHANGES;
use crate::state::{EditorRailTab, WorkbenchState};
use crate::theme::SagePalette;

pub(super) struct BranchPopoverProps<'a> {
    pub active_project: Option<&'a ProjectSummary>,
    pub repositories: &'a ProjectRepositoryStatus,
    pub branch_list: Option<&'a LocalBranchList>,
    pub branch_loading: bool,
    pub branch_filter: &'a str,
    pub creating_branch: bool,
    pub prs: &'a [ChatPullRequest],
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
        let dirty = primary.changes.len();
        let dirty_truncated = props.repositories.truncated || is_root_truncated(primary);
        let dirty_label = format_branch_changed_label(dirty, MAX_GIT_CHANGES, dirty_truncated);
        let repo_label = resolve_repo_name(props.active_project, &primary.root_id);
        let root_id = primary.root_id.clone();

        pop = pop.child(
            h_flex()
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
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_primary)
                        .child(repo_label),
                )
                .when(dirty > 0 || dirty_truncated, |r| {
                    r.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(palette.warning)
                            .child(dirty_label),
                    )
                }),
        );

        pop = pop.child(branch_input_box(filter_input, true, true, palette));

        let mut list = v_flex()
            .id(SharedString::from(format!("br-list-{slot_tag}")))
            .max_h(px(210.0))
            .gap(px(1.0))
            .overflow_y_scrollbar();

        if props.branch_loading && props.branch_list.is_none() {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(8.0))
                    .text_size(px(11.5))
                    .text_color(palette.text_muted)
                    .child("Loading branches…"),
            );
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
                list = list.child(
                    h_flex()
                        .id(SharedString::from(format!("br-opt-{slot_tag}-{idx}")))
                        .h(px(30.0))
                        .px(px(8.0))
                        .gap(px(8.0))
                        .items_center()
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .when(is_cur, |d| d.bg(palette.row_selected))
                        .hover(move |s| s.bg(hover))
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
                h_flex()
                    .id(SharedString::from(format!("br-new-{slot_tag}")))
                    .h(px(28.0))
                    .px(px(8.0))
                    .gap(px(8.0))
                    .items_center()
                    .rounded(px(7.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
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

    pop.child(
        div()
            .h(px(1.0))
            .bg(palette.hairline)
            .my(px(2.0))
            .mx(px(4.0)),
    )
    .child(
        h_flex()
            .id(SharedString::from(format!("br-open-git-{slot_tag}")))
            .h(px(28.0))
            .px(px(8.0))
            .gap(px(8.0))
            .items_center()
            .rounded(px(7.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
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
