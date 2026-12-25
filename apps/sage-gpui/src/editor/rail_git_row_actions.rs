//! What can be done with a changed file or folder, and the question before a discard.

use gpui::{AnyElement, Context, Div, SharedString, Stateful, div, prelude::*, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, IconName, Sizable as _, v_flex};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_workspace::resource_trash::TRASH_NAME;

use crate::popover::bounds_tracker;
use crate::shell::DismissOverlay;
use crate::ui::{confirm_buttons, first_click, panel_icon_button};

use super::git_rules::{conflict_sides, is_safe_discard, is_untracked};
use super::rail::EditorRail;
use super::rail_git_questions::{Resolution, keep_in_question};
use super::rail_git_rows::{ChangeGroup, ChangeRows};

type Cx<'a> = Context<'a, EditorRail>;

impl ChangeRows<'_> {
    pub(super) fn actions(
        &self,
        id: &str,
        files: &[&FileChange],
        open: Option<&ResourceRef>,
        cx: &mut Cx,
    ) -> Vec<Button> {
        use GitFileMutationAction::{KeepOurs, KeepTheirs, MarkResolved, Stage, Unstage};
        let is_file = open.is_some();
        let mut buttons = Vec::new();
        if let Some(resource) = open.cloned() {
            let name = format!("{id}-file");
            buttons.push(
                panel_icon_button(name, IconName::FileText, "Open File").on_click(cx.listener(
                    move |rail, _, _, cx| {
                        cx.stop_propagation();
                        let resource = resource.clone();
                        rail.state
                            .update(cx, |state, cx| state.open_file_tab(resource, cx));
                    },
                )),
            );
        }
        let resources: Vec<ResourceRef> =
            files.iter().map(|change| change.resource.clone()).collect();
        let change = |button: Button, action| {
            let (root_id, resources) = (self.root_id.to_owned(), resources.clone());
            let row = id.to_owned();
            button
                .disabled(self.git.busy)
                .on_click(first_click(cx.listener(move |rail, event, window, cx| {
                    cx.stop_propagation();
                    rail.git.list.select_by_keyboard(&row, event, window, cx);
                    let (root_id, resources) = (root_id.clone(), resources.clone());
                    rail.git
                        .change_files(&rail.state, root_id, resources, action, cx);
                })))
        };
        match self.group {
            ChangeGroup::Conflicts => {
                let Some(file) = open else {
                    return buttons;
                };
                let resolve = |button: Button, action, version| {
                    let resolution = Resolution {
                        file: file.clone(),
                        action,
                        version,
                    };
                    let row = id.to_owned();
                    button
                        .disabled(self.git.busy)
                        .on_click(first_click(cx.listener(move |rail, event, window, cx| {
                            cx.stop_propagation();
                            rail.git.list.select_by_keyboard(&row, event, window, cx);
                            rail.git
                                .resolve_conflict(&rail.state, resolution.clone(), false, cx);
                        })))
                };
                let sides = conflict_sides(self.sequence);
                for ((label, version), action) in sides.into_iter().zip([KeepOurs, KeepTheirs]) {
                    let button = Button::new(SharedString::from(format!("{id}-{label}")))
                        .xsmall()
                        .ghost()
                        .compact()
                        .label(label)
                        .tooltip(format!("Keep {version}"));
                    buttons.push(resolve(button, action, version));
                }
                let selector = format!("{id}-resolved");
                let done = panel_icon_button(selector.clone(), IconName::Check, "Mark as Resolved")
                    .debug_selector(move || selector);
                buttons.push(resolve(done, MarkResolved, ""));
            }
            ChangeGroup::Staged => {
                let label = if is_file {
                    "Unstage Changes"
                } else {
                    "Unstage Folder"
                };
                let button = panel_icon_button(format!("{id}-unstage"), IconName::Minus, label);
                buttons.push(change(button, Unstage));
            }
            ChangeGroup::Changes => {
                let label = if is_file {
                    "Stage Changes"
                } else {
                    "Stage Folder"
                };
                let button = panel_icon_button(format!("{id}-stage"), IconName::Plus, label);
                let stage = change(button, Stage);
                if files
                    .iter()
                    .any(|file| is_safe_discard(file) || is_untracked(file))
                {
                    let (name, question) = (format!("{id}-disc"), id.to_owned());
                    let selector = name.clone();
                    let label = match (is_file, files.iter().all(|file| is_untracked(file))) {
                        (true, true) => format!("Move to {TRASH_NAME}"),
                        (true, false) => "Discard Changes".into(),
                        (false, _) => "Discard Folder Changes".into(),
                    };
                    buttons.push(
                        panel_icon_button(name, IconName::Undo2, label)
                            .debug_selector(move || selector)
                            .disabled(self.git.busy)
                            .on_click(cx.listener(move |rail, _, window, cx| {
                                cx.stop_propagation();
                                rail.git.ask_to_discard(question.clone(), window, cx);
                            })),
                    );
                }
                buttons.push(stage);
            }
        }
        buttons
    }

    pub(super) fn discard_question(
        &self,
        row: Stateful<Div>,
        id: &str,
        files: &[&FileChange],
        cx: &mut Cx,
    ) -> AnyElement {
        let p = self.palette;
        let pick = |wanted: fn(&FileChange) -> bool| -> Vec<ResourceRef> {
            let files = files.iter().filter(|file| wanted(file));
            files.map(|file| file.resource.clone()).collect()
        };
        let (changed, new) = (pick(is_safe_discard), pick(is_untracked));
        let count = |files: usize, kind: &str| match files {
            1 => format!("1 {kind}file"),
            _ => format!("{files} {kind}files"),
        };
        let question = match (changed.len(), new.len()) {
            (0, new) => format!("Move {} to the {TRASH_NAME}?", count(new, "new ")),
            (changed, 0) => format!("Discard the changes in {}?", count(changed, "")),
            (changed, new) => format!(
                "Discard the changes in {} and move {} to the {TRASH_NAME}?",
                count(changed, ""),
                count(new, "new ")
            ),
        };
        let label = if changed.is_empty() {
            format!("Move to {TRASH_NAME}")
        } else {
            "Discard".into()
        };
        let (rail, cancel) = (cx.entity(), cx.entity());
        let (root_id, row_id) = (self.root_id.to_owned(), id.to_owned());
        let buttons = confirm_buttons(
            id,
            label,
            p,
            Some(&self.git.question_focus),
            move |window, cx| {
                cancel.update(cx, |rail, cx| rail.git.cancel_question(window, cx));
            },
            move |window, cx| {
                let (root_id, changed, new) = (root_id.clone(), changed.clone(), new.clone());
                rail.update(cx, |rail, cx| {
                    rail.git.list.select(&row_id, window, cx);
                    rail.git
                        .discard_files(&rail.state, root_id, changed, new, cx);
                });
            },
        );
        v_flex()
            .on_any_mouse_down(keep_in_question(&self.git.question_focus))
            .on_action(cx.listener(|rail, _: &DismissOverlay, window, cx| {
                rail.git.cancel_question(window, cx);
            }))
            .relative()
            .py(px(4.0))
            .pr(px(6.0))
            .gap(px(4.0))
            .rounded(px(4.0))
            .bg(p.danger_surface)
            .child(row)
            .child(
                div()
                    .px(px(8.0))
                    .text_size(px(12.0))
                    .text_color(p.text_primary)
                    .child(question),
            )
            .child(buttons)
            .child(bounds_tracker(self.git.list.selected_bounds.clone()))
            .into_any_element()
    }
}
