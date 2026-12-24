//! One group of changes: its heading with the count and the actions for all of its files.

use gpui::{
    ClickEvent, Context, Div, FontWeight, Role, SharedString, Stateful, div, prelude::*, px,
    transparent_black,
};
use gpui_component::button::Button;
use gpui_component::{Disableable as _, Icon, IconName, h_flex, v_flex};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;

use crate::ui::{first_click, panel_icon_button};

use super::git_rules::is_safe_discard;
use super::rail::EditorRail;
use super::rail_git_rows::{ChangeGroup, ChangeRows, reveal};

pub(super) fn render_group(
    rows: &ChangeRows<'_>,
    title: &'static str,
    entries: &[&FileChange],
    count: String,
    cx: &mut Context<EditorRail>,
) -> Div {
    let p = rows.palette;
    let (root_id, key) = (rows.root_id.to_owned(), rows.group.key());
    let collapsed = rows.git.collapsed_groups.contains(&(root_id.clone(), key));
    let name = SharedString::from(format!("scm-group-{key}-{root_id}"));
    let actions = group_actions(rows, entries, cx).into_iter();
    let heading: Stateful<Div> = h_flex()
        .id(name.clone())
        .debug_selector(move || format!("scm-group-{key}"))
        .group(name.clone())
        .role(Role::Button)
        .aria_label(title)
        .aria_expanded(!collapsed)
        .h(px(22.0))
        .flex_shrink_0()
        .px(px(4.0))
        .gap(px(5.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(transparent_black())
        .tab_index(0)
        .focus_visible(move |heading| heading.border_color(p.accent))
        .cursor_pointer()
        .hover(move |heading| heading.bg(p.row_hover))
        .on_click(cx.listener(move |rail, _, _, cx| {
            rail.git.toggle_group(root_id.clone(), key, cx);
        }))
        .child(
            Icon::new(if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .size(px(14.0))
            .text_color(p.text_secondary),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .when(rows.group == ChangeGroup::Conflicts, |title| {
                    title.text_color(p.danger)
                })
                .child(title),
        )
        .child(
            h_flex()
                .gap(px(2.0))
                .children(actions.map(|button| reveal(button, &name, p).into_any_element())),
        )
        .child(
            div()
                .flex_shrink_0()
                .min_w(px(18.0))
                .h(px(18.0))
                .px(px(5.0))
                .rounded(px(9.0))
                .bg(p.row_selected)
                .text_center()
                .text_size(px(10.0))
                .line_height(px(18.0))
                .child(count),
        );
    v_flex()
        .w_full()
        .px(px(4.0))
        .child(heading)
        .when(!collapsed, |group| group.children(rows.render(entries, cx)))
}

fn group_actions(
    rows: &ChangeRows<'_>,
    entries: &[&FileChange],
    cx: &mut Context<EditorRail>,
) -> Vec<Button> {
    let (icon, label, action) = match rows.group {
        ChangeGroup::Conflicts => return Vec::new(),
        ChangeGroup::Staged => (
            IconName::Minus,
            "Unstage All Changes",
            GitFileMutationAction::Unstage,
        ),
        ChangeGroup::Changes => (
            IconName::Plus,
            "Stage All Changes",
            GitFileMutationAction::Stage,
        ),
    };
    let mut buttons = Vec::new();
    let id = |name: &str| SharedString::from(format!("scm-{name}-{}", rows.root_id));
    if rows.group == ChangeGroup::Changes && entries.iter().any(|change| is_safe_discard(change)) {
        let root_id = rows.root_id.to_owned();
        buttons.push(
            panel_icon_button(id("discard-all"), IconName::Undo2, "Discard All Changes")
                .disabled(rows.git.busy)
                .on_click(cx.listener(move |rail, _, _, cx| {
                    cx.stop_propagation();
                    rail.git
                        .ask_to_discard_all(&rail.state, root_id.clone(), cx);
                })),
        );
    }
    let root_id = rows.root_id.to_owned();
    let resources: Vec<ResourceRef> = entries
        .iter()
        .map(|change| change.resource.clone())
        .collect();
    let is_filtered = rows.filter_active;
    let name = format!("scm-{}-all", rows.group.key());
    buttons.push(
        panel_icon_button(id(label), icon, label)
            .debug_selector(move || name.clone())
            .disabled(rows.git.busy)
            .on_click(first_click(cx.listener(move |rail, event, _, cx| {
                cx.stop_propagation();
                if ClickEvent::is_keyboard(event) {
                    rail.git.focus_changes(cx);
                }
                let (root_id, resources) = (root_id.clone(), resources.clone());
                let git = &mut rail.git;
                if is_filtered {
                    git.change_files(&rail.state, root_id, resources, action, cx);
                } else {
                    git.change_all(&rail.state, root_id, resources, action, cx);
                }
            }))),
    );
    buttons
}
