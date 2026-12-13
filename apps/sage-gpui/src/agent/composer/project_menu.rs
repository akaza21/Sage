//! Searchable Workspace folder picker (`Workspace folder`, enlarged borderless search across
//! all configured projects by name and path, `+ New project`, `Don't work in a project`).

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, deferred, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_domain::project::ProjectListItem;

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

pub(super) fn project_matches_query(proj: &ProjectListItem, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if proj.name.to_lowercase().contains(needle) {
        return true;
    }
    proj.parent_path
        .as_deref()
        .is_some_and(|p| p.to_lowercase().contains(needle))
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
        .max_h(px(220.0))
        .gap(px(1.0))
        .overflow_y_scrollbar();

    let mut matched = 0usize;
    for (idx, proj) in projects.iter().enumerate() {
        if !project_matches_query(proj, &needle) {
            continue;
        }
        matched += 1;
        let on = !is_projectless && active_project_id == Some(proj.id.as_str());
        let (pid, st, comp) = (proj.id.clone(), state.clone(), composer.clone());
        let path_hint = proj.parent_path.clone();
        list = list.child(
            h_flex()
                .id(SharedString::from(format!("proj-opt-{slot_tag}-{idx}")))
                .min_h(px(36.0))
                .px(px(8.0))
                .py(px(4.0))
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
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(1.0))
                        .child(
                            div()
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
                        .when_some(path_hint, |col, path| {
                            col.child(
                                div()
                                    .truncate()
                                    .text_size(px(10.5))
                                    .text_color(palette.text_dim)
                                    .child(path),
                            )
                        }),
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
                .py(px(8.0))
                .text_size(px(12.0))
                .text_color(palette.text_dim)
                .child(if projects.is_empty() {
                    "No projects configured yet"
                } else {
                    "No matching projects"
                }),
        );
    }

    popover_shell(palette)
        .w(px(304.0))
        .max_w_full()
        .gap(px(3.0))
        .child(popover_header(
            "Workspace folder",
            format!("proj-close-{slot_tag}"),
            palette,
            composer,
        ))
        .child(
            h_flex()
                .h(px(34.0))
                .px(px(10.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(8.0))
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
                .child(
                    Icon::new(IconName::Search)
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(palette.text_muted),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(filter_input)
                            .small()
                            .appearance(false)
                            .bordered(false)
                            .cleanable(true)
                            .text_size(px(13.0))
                            .p_0(),
                    ),
                ),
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

/// Renders the searchable Workspace folder picker anchored directly beneath the hero
/// `"Choose project"` button when opened from the empty-state landing view.
pub(in crate::agent) fn render_hero_project_popover(
    slot_tag: &str,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
    cx: &App,
) -> Option<AnyElement> {
    let comp_ref = composer.read(cx);
    if !comp_ref.is_hero_project_popover_open() {
        return None;
    }
    let filter_input = comp_ref.project_filter_input.clone();
    let filter_query = filter_input.read(cx).value().to_string();
    let s = state.read(cx);
    let pop = render_project_popover(
        &ProjectPopoverProps {
            projects: &s.projects,
            active_project_id: s.active_project.as_ref().map(|p| p.id.as_str()),
            is_projectless: s.is_active_project_private() || s.active_project.is_none(),
            filter_query: &filter_query,
            slot_tag,
        },
        &filter_input,
        palette,
        state,
        composer,
    );
    let dismiss_c = composer.clone();
    Some(
        deferred(
            div()
                .id(SharedString::from(format!(
                    "hero-proj-pop-anchor-{slot_tag}"
                )))
                .absolute()
                .top_full()
                .left(px(-96.0))
                .mt(px(6.0))
                .on_mouse_down_out(move |ev: &gpui::MouseDownEvent, _, cx| {
                    dismiss_c.update(cx, |this, cx| {
                        this.dismiss_popover_outside(ev.button, cx);
                    });
                })
                .child(pop),
        )
        .with_priority(2)
        .into_any_element(),
    )
}
