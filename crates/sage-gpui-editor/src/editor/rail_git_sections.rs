//! One group of changes: its heading with the count and the actions for all of its files.

use gpui::{ClickEvent, Context, Div, FontWeight, SharedString, div, prelude::*, px};
use gpui_component::button::Button;
use gpui_component::{Disableable as _, IconName, h_flex, v_flex};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;

use sage_gpui_core::ui::{first_click, fold_icon, panel_icon_button};

use super::git_rules::is_safe_discard;
use super::rail::EditorRail;
use super::rail_git_rows::{ChangeGroup, ChangeRows, reveal};
use super::rail_rows::{count_pill, row_icon, side_bar_row};
use sage_gpui_core::theme::ui_px;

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
    let heading = side_bar_row(name.to_string(), false, p)
        .debug_selector(move || format!("scm-group-{key}"))
        .group(name.clone())
        .aria_label(title)
        .aria_expanded(!collapsed)
        .flex_shrink_0()
        .px(px(4.0))
        .gap(px(5.0))
        .on_click(cx.listener(move |rail, _, _, cx| {
            rail.git.toggle_group(root_id.clone(), key, cx);
        }))
        .child(row_icon(fold_icon(!collapsed), p))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(ui_px(13.0))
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
        .child(count_pill(count, p));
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
                    rail.ask_to_discard_all(root_id.clone(), cx);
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
                    rail.focus_changes(cx);
                }
                let (root_id, resources) = (root_id.clone(), resources.clone());
                if is_filtered {
                    rail.change_files(root_id, resources, action, cx);
                } else {
                    rail.change_all(root_id, resources, action, cx);
                }
            }))),
    );
    buttons
}
