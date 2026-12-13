//! Searchable Project picker (`Workspace folder`, `+ New project`, `Don't work in a project`)
//! and Branch popover for the composer footer.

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
use sage_domain::project::ProjectListItem;
use sage_domain::repository::ProjectRepositoryStatus;
use sage_workbench_store::ChatPullRequest;

use super::ComposerView;
use super::location_menus::popover_header;
use super::popovers::popover_shell;
use crate::state::{WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;

pub(super) struct ProjectPopoverProps<'a> {
    pub projects: &'a [ProjectListItem],
    pub active_project_id: Option<&'a str>,
    pub is_projectless: bool,
    pub filter_query: &'a str,
    pub slot_tag: &'a str,
}

pub(super) fn render_project_popover(
    props: &ProjectPopoverProps<'_>,
    filter_input: &Entity<InputState>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let ProjectPopoverProps {
        projects,
        active_project_id,
        is_projectless,
        filter_query,
        slot_tag,
    } = *props;
    let hover = palette.row_hover;
    let needle = filter_query.trim().to_lowercase();
    let (new_st, new_c, none_st, none_c) = (
        state.clone(),
        composer.clone(),
        state.clone(),
        composer.clone(),
    );

    let mut list = v_flex()
        .id(SharedString::from(format!("proj-pick-list-{slot_tag}")))
        .max_h(px(200.0))
        .gap(px(1.0))
        .overflow_y_scrollbar();

    let mut matched = 0usize;
    for (idx, proj) in projects.iter().enumerate() {
        if !needle.is_empty() && !proj.name.to_lowercase().contains(&needle) {
            continue;
        }
        matched += 1;
        let on = !is_projectless && active_project_id == Some(proj.id.as_str());
        let (pid, st, comp) = (proj.id.clone(), state.clone(), composer.clone());
        list = list.child(
            h_flex()
                .id(SharedString::from(format!("proj-opt-{slot_tag}-{idx}")))
                .h(px(32.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .when(on, |d| d.bg(palette.row_selected))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, win, cx| {
                    st.update(cx, |s, cx| s.attach_active_chat_to_project(&pid, cx));
                    comp.update(cx, |c, cx| c.close_popover(win, cx));
                })
                .child(
                    Icon::new(IconName::Folder)
                        .size(px(14.0))
                        .text_color(if on {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .when(on, |d| d.font_weight(FontWeight::MEDIUM))
                        .text_color(if on {
                            palette.text_primary
                        } else {
                            palette.text_body
                        })
                        .child(proj.name.clone()),
                )
                .when(on, |r| {
                    r.child(
                        Icon::new(IconName::Check)
                            .size(px(13.0))
                            .text_color(palette.text_primary),
                    )
                }),
        );
    }

    if matched == 0 {
        list = list.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(px(11.5))
                .text_color(palette.text_dim)
                .child(if projects.is_empty() {
                    "No projects yet"
                } else {
                    "No matching projects"
                }),
        );
    }

    popover_shell(palette)
        .w(px(268.0))
        .max_w_full()
        .gap(px(3.0))
        .child(popover_header(
            "Workspace folder",
            format!("proj-close-{slot_tag}"),
            palette,
            composer,
        ))
        .child(
            div()
                .px(px(4.0))
                .pb(px(2.0))
                .child(Input::new(filter_input).xsmall()),
        )
        .child(list)
        .child(
            div()
                .h(px(1.0))
                .bg(palette.hairline)
                .my(px(3.0))
                .mx(px(4.0)),
        )
        .child(
            h_flex()
                .id(SharedString::from(format!("proj-new-{slot_tag}")))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, win, cx| {
                    new_c.update(cx, |c, cx| c.close_popover(win, cx));
                    prompt_open_project_folder(new_st.clone(), cx);
                })
                .child(
                    Icon::new(IconName::Plus)
                        .size(px(14.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(palette.text_body)
                        .child("New project"),
                ),
        )
        .child(
            h_flex()
                .id(SharedString::from(format!("proj-none-{slot_tag}")))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(move |_, win, cx| {
                    none_st.update(cx, |s, cx| s.detach_to_projectless_chat(cx));
                    none_c.update(cx, |c, cx| c.close_popover(win, cx));
                })
                .child(
                    Icon::new(IconName::Close)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .text_color(if is_projectless {
                            palette.text_primary
                        } else {
                            palette.text_body
                        })
                        .child("Don't work in a project"),
                )
                .when(is_projectless, |r| {
                    r.child(
                        Icon::new(IconName::Check)
                            .size(px(13.0))
                            .text_color(palette.text_primary),
                    )
                }),
        )
        .into_any_element()
}

pub(super) fn render_branch_popover(
    repositories: &ProjectRepositoryStatus,
    prs: &[ChatPullRequest],
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = palette.row_hover;
    let (ed_st, ed_c) = (state.clone(), composer.clone());
    let mut pop = popover_shell(palette)
        .w(px(272.0))
        .max_w_full()
        .gap(px(3.0))
        .child(popover_header(
            "Repository & branch",
            format!("br-close-{slot_tag}"),
            palette,
            composer,
        ));

    if repositories.roots.is_empty() {
        pop = pop.child(
            div()
                .px(px(8.0))
                .py(px(6.0))
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child("No Git repository detected."),
        );
    } else {
        for root in repositories.roots.iter().take(4) {
            let branch = root.branch.as_deref().unwrap_or("detached");
            let dirty = root.changes.len();
            pop = pop.child(
                v_flex()
                    .px(px(8.0))
                    .py(px(5.0))
                    .gap(px(3.0))
                    .rounded(px(8.0))
                    .bg(palette.row_hover.opacity(0.5))
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .items_center()
                            .child(
                                Icon::new(AssetIcon::GitBranch)
                                    .size(px(13.0))
                                    .text_color(palette.text_primary),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.text_primary)
                                    .child(branch.to_owned()),
                            )
                            .when(dirty > 0, |r| {
                                r.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(palette.warning)
                                        .child(format!("{dirty} changed")),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text_dim)
                            .truncate()
                            .child(root.root_id.clone()),
                    ),
            );
        }
    }

    if let Some(pr) = prs.first() {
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
