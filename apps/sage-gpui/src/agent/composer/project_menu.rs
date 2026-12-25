//! Searchable Workspace folder picker (enlarged borderless search across
//! all configured projects by name and path, `+ New project`, `Don't work in a project`).

use gpui::{
    AnyElement, App, Entity, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::InputState;
use gpui_component::{Icon, IconName};
use sage_domain::project::ProjectListItem;

use super::branch_menu::branch_input_box;
use super::popovers::{empty_hint, name_and_detail, picker_row};
use super::queued::{composer_popover_id, with_menu_keys};
use super::{ComposerPopover, ComposerView};
use crate::popover::{popover_surface, render_anchored_popover};
use crate::state::{WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, MenuRow, MenuScroll, picks, project_mark};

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
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let ProjectPopoverProps {
        projects,
        active_project_id,
        is_projectless,
        filter_query,
        slot_tag,
    } = *props;
    let needle = filter_query.trim().to_lowercase();
    let rows: Vec<_> = projects
        .iter()
        .enumerate()
        .filter(|(_, project)| project_matches_query(project, &needle))
        .map(|(idx, project)| {
            let on = !is_projectless && active_project_id == Some(project.id.as_str());
            let (id, name) = (project.id.clone(), project.name.clone());
            let check = on.then(|| {
                Icon::new(IconName::Check)
                    .size(px(13.0))
                    .text_color(palette.text_primary)
            });
            picker_row(format!("proj-opt-{slot_tag}-{idx}"), palette)
                .menu_stop(name.clone(), palette)
                .h_auto()
                .min_h(px(36.0))
                .px(px(8.0))
                .py(px(4.0))
                .when(on, |row| row.bg(palette.row_selected))
                .on_click(picks(composer, move |c, window, cx| {
                    c.choose_project(Some(&id), cx);
                    c.close_popover(window, cx);
                }))
                .child(project_mark(&project.name, px(20.0), palette))
                .child(name_and_detail(
                    name,
                    project.parent_path.clone(),
                    on,
                    palette,
                ))
                .children(check)
        })
        .collect();
    let hint = rows.is_empty().then(|| {
        let text = if projects.is_empty() {
            "No projects configured yet"
        } else {
            "No matching projects"
        };
        empty_hint(text, palette).text_color(palette.text_dim)
    });
    let list = MenuScroll::new(format!("proj-pick-list-{slot_tag}"), px(220.0))
        .children(rows)
        .children(hint);

    popover_surface(palette)
        .w(px(304.0))
        .max_w_full()
        .gap(px(3.0))
        .child(branch_input_box(filter_input, true, true, palette))
        .child(list)
        .child(crate::ui::menu_separator(palette))
        .child(
            MenuRow::new(format!("proj-new-{slot_tag}"), "New project")
                .icon(IconName::Plus)
                .on_pick(palette, composer, |c, window, cx| {
                    c.close_popover(window, cx);
                    prompt_open_project_folder(c.state.clone(), cx);
                })
                .keyboard_stop(palette),
        )
        .child(
            MenuRow::new(format!("proj-none-{slot_tag}"), "Don't work in a project")
                .icon(IconName::Close)
                .checked(is_projectless)
                .on_pick(palette, composer, |c, window, cx| {
                    c.choose_project(None, cx);
                    c.close_popover(window, cx);
                })
                .keyboard_stop(palette),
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
    cx: &mut App,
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
        composer,
    );
    let dismiss_c = composer.clone();
    let anchor = div().absolute().top_full().left(px(-96.0)).mt(px(6.0));
    let anchor = with_menu_keys(anchor, &comp_ref.menu_focus);
    let id = composer_popover_id(slot_tag, ComposerPopover::Project, true);
    Some(render_anchored_popover(
        id,
        anchor,
        pop,
        move |cx| dismiss_c.update(cx, |this, cx| this.dismiss_popover_silent_if_open(cx)),
        cx,
    ))
}
