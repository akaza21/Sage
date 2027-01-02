//! Searchable Workspace folder picker (enlarged borderless search across
//! all configured projects by name and path, `+ New project`, `Don't work in a project`).

use gpui::{
    AnyElement, App, Entity, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::IconName;
use sage_domain::project::ProjectListItem;

use super::branch_menu::branch_input_box;
use super::popovers::{empty_hint, name_and_detail, picker_row};
use super::queued::composer_popover_id;
use super::target::slot_project;
use super::{ComposerPopover, ComposerView};
use sage_gpui_core::popover::{popover_surface, render_anchored_popover};
use sage_gpui_core::state::prompt_open_project_folder;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{
    KeyboardStop as _, MenuRow, MenuScroll, menu_separator, picks, project_mark, tinted_icon,
    with_menu_keys,
};

pub(super) fn project_matches_query(proj: &ProjectListItem, needle: &str) -> bool {
    let has_needle = |text: &String| text.to_lowercase().contains(needle);
    has_needle(&proj.name) || proj.parent_path.as_ref().is_some_and(has_needle)
}

pub(super) fn render_project_popover(
    view: &ComposerView,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
    cx: &App,
) -> AnyElement {
    let (s, slot_tag) = (view.state.read(cx), view.slot.tag());
    let chosen = slot_project(s, view.slot);
    let filter_input = &view.project_filter_input;
    let needle = filter_input.read(cx).value().trim().to_lowercase();
    let rows: Vec<_> = s
        .listed_projects()
        .enumerate()
        .filter(|(_, project)| project_matches_query(project, &needle))
        .map(|(idx, project)| {
            let on = chosen
                .as_ref()
                .is_some_and(|chosen| chosen.id == project.id);
            let (id, name) = (project.id.clone(), project.name.clone());
            let check = on.then(|| tinted_icon(IconName::Check, 13.0, palette.accent));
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
        let text = if s.listed_projects().next().is_none() {
            let computer = s.host_display_name(&s.active_host_id());
            format!("No projects on {computer} yet")
        } else {
            "No matching projects".to_owned()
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
        .child(menu_separator(palette))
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
                .checked(chosen.is_none())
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
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
    cx: &mut App,
) -> Option<AnyElement> {
    let view = composer.read(cx);
    if !view.is_hero_project_popover_open() {
        return None;
    }
    let pop = render_project_popover(view, palette, composer, cx);
    let dismiss_c = composer.clone();
    let anchor = div().absolute().top_full().left(px(-96.0)).mt(px(6.0));
    let anchor = with_menu_keys(anchor, &view.menu_focus);
    let id = composer_popover_id(view.slot.tag(), ComposerPopover::Project, true);
    Some(render_anchored_popover(
        id,
        anchor,
        pop,
        move |cx| dismiss_c.update(cx, |this, cx| this.dismiss_popover_silent_if_open(cx)),
        cx,
    ))
}
