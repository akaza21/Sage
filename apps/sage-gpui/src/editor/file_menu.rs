use gpui::{AnyElement, App, Context, Entity, Window};
use sage_domain::resource::ResourceRef;

use crate::editor::{
    CopyFile, CopyFilePath, CutFile, DeleteEntry, OpenToTheSide, PasteFile, RenameFile, RevealFile,
};
use crate::file_actions::{MenuTarget, copy_full_path, system_file_rows};
use crate::popover::closing;
use crate::shell::keys_of;
use crate::state::{EditorRailTab, EditorSideAt, SideCommand, WorkbenchState};
use crate::ui::{ContextMenu, ContextMenuItem, copy_and_toast};

use super::EditorView;
use super::code_tab_bar::file_basename;
use super::rail::{EditorRail, project_and_runtime};
use super::rail_activity::activity_bar_menu;
use super::rail_explorer_move::folder_of;
use super::rail_git_worktree_rows::worktree_menu;

const MENU_ID: &str = "editor-file-ctx";
const MENU_WIDTH: f32 = 260.0;

#[derive(Clone, Copy)]
pub(super) enum ClosedTabs {
    Others,
    ToTheRight,
    Saved,
    All,
}

fn copy_rows(
    state: &Entity<WorkbenchState>,
    project_id: &str,
    resource: &ResourceRef,
    keys: String,
) -> Vec<ContextMenuItem> {
    let copy = |id, label, text: String| {
        let state = state.clone();
        ContextMenuItem::new(id, label, move |_, cx| {
            copy_and_toast(&state, text.clone(), "Copied the path", cx);
        })
    };
    let (path_state, project_id) = (state.clone(), project_id.to_owned());
    let file = resource.clone();
    let full = ContextMenuItem::new("file-ctx-copy-path", "Copy Path", move |_, cx| {
        copy_full_path(&path_state, &project_id, &file, cx);
    })
    .keys(keys);
    let relative = resource.relative_path.clone();
    let relative = (!relative.is_empty())
        .then(|| copy("file-ctx-copy-relative", "Copy Relative Path", relative));
    [full].into_iter().chain(relative).collect()
}

impl EditorView {
    pub(super) fn render_file_menu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.file_menu.clone()?;
        let groups = match &menu.target {
            MenuTarget::TreeEntry { resource, is_dir } => {
                self.tree_entry_rows(resource, *is_dir, cx)
            }
            MenuTarget::Tab { at, tab_id } => self.tab_rows(*at, tab_id, cx),
            MenuTarget::ActivityBar => Some(activity_bar_menu(&self.state, cx)),
            MenuTarget::Worktree { root_id, path } => worktree_menu(&self.rail, root_id, path, cx),
        }?;
        let palette = self.state.read(cx).palette();
        let menu = ContextMenu::new(MENU_ID, menu.position.into(), groups).width(MENU_WIDTH);
        let close = closing(&cx.entity(), |view| view.file_menu.take().is_some());
        Some(menu.render(palette, window, close, cx))
    }

    fn tree_entry_rows(
        &self,
        resource: &ResourceRef,
        is_dir: bool,
        cx: &App,
    ) -> Option<Vec<Vec<ContextMenuItem>>> {
        let state = &self.state;
        let (project_id, _) = project_and_runtime(state, cx)?;
        let in_rail =
            |id, label, run: fn(&mut EditorRail, &ResourceRef, &mut Context<EditorRail>)| {
                let (rail, resource) = (self.rail.clone(), resource.clone());
                ContextMenuItem::new(id, label, move |_, cx| {
                    rail.update(cx, |rail, cx| run(rail, &resource, cx));
                })
            };
        let opening = if is_dir {
            vec![
                in_rail("file-ctx-new-file", "New File…", |rail, _, cx| {
                    rail.explorer.start_new_file(&rail.state, cx);
                }),
                in_rail("file-ctx-new-folder", "New Folder…", |rail, _, cx| {
                    rail.explorer.start_new_folder(&rail.state, cx);
                }),
            ]
        } else {
            let repositories = &state.read(cx).repositories;
            let mut changes = repositories.roots.iter().flat_map(|root| &root.changes);
            let is_changed = changes.any(|change| change.resource == *resource);
            vec![
                in_rail("file-ctx-open", "Open", |rail, file, cx| {
                    rail.state
                        .update(cx, |state, cx| state.open_file_tab(file.clone(), cx));
                })
                .keys("Enter"),
                in_rail("file-ctx-open-beside", "Open to the Side", |rail, _, cx| {
                    rail.explorer.open_selected_beside(&rail.state, cx);
                })
                .keys(keys_of(&OpenToTheSide, cx)),
                in_rail("file-ctx-open-changes", "Open Changes", |rail, file, cx| {
                    rail.state
                        .update(cx, |state, cx| state.open_diff_tab(file.clone(), cx));
                })
                .only_if(is_changed),
            ]
        };
        let (host_id, host_os) = {
            let s = state.read(cx);
            (s.active_host_id(), s.active_host_os())
        };
        let mut in_system =
            system_file_rows(state, host_id, host_os, &project_id, resource, is_dir);
        if host_id.is_local() {
            let reveal = in_system.pop();
            in_system.extend(reveal.map(|reveal| reveal.keys(keys_of(&RevealFile, cx))));
        }
        in_system.push(in_rail(
            "file-ctx-terminal",
            "Open in Integrated Terminal",
            |rail, entry, cx| {
                let is_dir = entry.relative_path.is_empty() || rail.explorer.tree.is_dir(entry);
                let folder = if is_dir {
                    entry.clone()
                } else {
                    folder_of(entry)
                };
                rail.terminals
                    .update(cx, |dock, cx| dock.open_in_folder(folder, cx));
            },
        ));
        let explorer = &self.rail.read(cx).explorer;
        let mut comparing = Vec::new();
        if !is_dir {
            comparing.push(in_rail(
                "file-ctx-select-for-compare",
                "Select for Compare",
                |rail, file, _| rail.explorer.file_to_compare = Some(file.clone()),
            ));
            if explorer
                .file_to_compare
                .as_ref()
                .is_some_and(|other| other != resource)
            {
                comparing.push(in_rail(
                    "file-ctx-compare",
                    "Compare with Selected",
                    EditorRail::compare_with_selected,
                ));
            }
        }
        let using = if is_dir {
            Vec::new()
        } else {
            vec![
                in_rail("file-ctx-add-to-chat", "Add to Chat", |rail, file, cx| {
                    rail.state
                        .update(cx, |state, cx| state.add_file_to_editor_chat(file, cx));
                })
                .only_if(state.read(cx).editor_chat().is_some()),
                in_rail(
                    "file-ctx-open-timeline",
                    "Open Timeline",
                    |rail, file, cx| {
                        rail.state
                            .update(cx, |state, cx| state.open_file_tab(file.clone(), cx));
                        rail.timeline
                            .update(cx, |timeline, cx| timeline.set_open(true, cx));
                    },
                ),
            ]
        };
        let is_root = resource.relative_path.is_empty();
        let (mut moving, mut editing) = (Vec::new(), Vec::new());
        if !is_dir {
            moving.push(
                in_rail("file-ctx-cut", "Cut", |rail, _, cx| {
                    rail.explorer.hold_selected(false, cx);
                })
                .keys(keys_of(&CutFile, cx)),
            );
            moving.push(
                in_rail("file-ctx-copy", "Copy", |rail, _, cx| {
                    rail.explorer.hold_selected(true, cx);
                })
                .keys(keys_of(&CopyFile, cx)),
            );
        }
        let holds_file = explorer.held_file.is_some();
        moving.push(
            in_rail("file-ctx-paste", "Paste", |rail, _, cx| {
                rail.paste(cx);
            })
            .keys(keys_of(&PasteFile, cx))
            .only_if(holds_file),
        );
        if !is_root {
            editing.push(
                in_rail("file-ctx-rename", "Rename…", |rail, file, cx| {
                    let name = file_basename(&file.relative_path).to_owned();
                    rail.explorer.start_rename(file.clone(), name, cx);
                })
                .keys(keys_of(&RenameFile, cx)),
            );
            editing.push(
                in_rail("file-ctx-trash", "Delete", |rail, entry, cx| {
                    let is_dir = rail.explorer.tree.is_dir(entry);
                    rail.request_trash(entry.clone(), is_dir, cx);
                })
                .keys(keys_of(&DeleteEntry, cx)),
            );
        }
        Some(vec![
            opening,
            in_system,
            comparing,
            using,
            moving,
            copy_rows(state, &project_id, resource, keys_of(&CopyFilePath, cx)),
            editing,
        ])
    }

    fn tab_rows(
        &self,
        at: EditorSideAt,
        tab_id: &str,
        cx: &Context<Self>,
    ) -> Option<Vec<Vec<ContextMenuItem>>> {
        let state = self.state.read(cx);
        let has_two = state.has_two_editor_sides();
        let sides = state.shown_editor_sides();
        let side = sides.into_iter().find(|side| side.at == at)?;
        let index = side.tabs.iter().position(|tab| tab.id == tab_id)?;
        let view = cx.entity();
        let in_view = |id, label, run: fn(&mut Self, EditorSideAt, &str, &mut Context<Self>)| {
            let (view, tab_id) = (view.clone(), tab_id.to_owned());
            ContextMenuItem::new(id, label, move |_, cx| {
                view.update(cx, |view, cx| run(view, at, &tab_id, cx));
            })
        };
        let tab = &side.tabs[index];
        let tabs = side.tabs.len();
        let close = in_view("tab-ctx-close", "Close", |view, at, tab_id, cx| {
            view.request_close_tabs(at, vec![tab_id.to_owned()], cx);
        });
        let closing = [
            ("others", "Close Others", ClosedTabs::Others, tabs > 1),
            (
                "right",
                "Close to the Right",
                ClosedTabs::ToTheRight,
                index + 1 < tabs,
            ),
            ("saved", "Close Saved", ClosedTabs::Saved, true),
            ("all", "Close All", ClosedTabs::All, true),
        ]
        .map(|(id, label, which, possible)| {
            let (view, tab_id) = (view.clone(), tab_id.to_owned());
            ContextMenuItem::new(format!("tab-ctx-close-{id}"), label, move |_, cx| {
                view.update(cx, |view, cx| view.close_tabs_like(which, at, &tab_id, cx));
            })
            .only_if(possible)
        });
        let on_tab = |id, label, command| {
            let (view, tab_id) = (view.clone(), tab_id.to_owned());
            ContextMenuItem::new(id, label, move |_, cx| {
                view.update(cx, |view, cx| view.run_on_tab(command, at, &tab_id, cx));
            })
        };
        let moving = match (has_two, at) {
            (true, EditorSideAt::Left) => vec![on_tab(
                "tab-ctx-move",
                "Move to the Right Side",
                SideCommand::MoveTabRight,
            )],
            (true, EditorSideAt::Right) => vec![on_tab(
                "tab-ctx-move",
                "Move to the Left Side",
                SideCommand::MoveTabLeft,
            )],
            (false, _) => vec![
                on_tab("tab-ctx-split", "Split Right", SideCommand::SplitRight)
                    .only_if(tabs > 1 || !tab.kind.exists_once()),
                on_tab(
                    "tab-ctx-move",
                    "Split and Move Right",
                    SideCommand::MoveTabRight,
                )
                .only_if(tabs > 1),
            ],
        };
        let mut groups = vec![[close].into_iter().chain(closing).collect()];
        if let Some((project_id, file)) = tab.kind.project_resource()
            && !file.is_untitled()
        {
            let mut paths = copy_rows(&self.state, project_id, file, String::new());
            paths.push(in_view(
                "tab-ctx-reveal",
                "Reveal in Explorer",
                |view, at, id, cx| view.reveal_in_explorer(at, id, cx),
            ));
            groups.push(paths);
            let (host_id, host_os) = {
                let s = self.state.read(cx);
                (s.active_host_id(), s.active_host_os())
            };
            groups.push(system_file_rows(
                &self.state,
                host_id,
                host_os,
                project_id,
                file,
                false,
            ));
        }
        groups.push(moving);
        Some(groups)
    }

    pub(super) fn close_tabs_like(
        &mut self,
        which: ClosedTabs,
        at: EditorSideAt,
        tab_id: &str,
        cx: &mut Context<Self>,
    ) {
        let sides = self.state.read(cx).shown_editor_sides();
        let Some(side) = sides.into_iter().find(|side| side.at == at) else {
            return;
        };
        let index = side.tabs.iter().position(|tab| tab.id == tab_id);
        let closes = |(position, tab): &(usize, crate::state::EditorTab)| match which {
            ClosedTabs::Others => tab.id != tab_id,
            ClosedTabs::ToTheRight => index.is_some_and(|index| *position > index),
            ClosedTabs::Saved => !tab.is_unsaved(),
            ClosedTabs::All => true,
        };
        let tabs = side.tabs.into_iter().enumerate().filter(closes);
        self.request_close_tabs(at, tabs.map(|(_, tab)| tab.id).collect(), cx);
    }

    fn run_on_tab(
        &self,
        command: SideCommand,
        at: EditorSideAt,
        tab_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, cx| {
            state.pick_editor_tab(at, tab_id.to_owned(), cx);
            state.run_side_command(command, cx);
        });
    }

    fn reveal_in_explorer(&self, at: EditorSideAt, tab_id: &str, cx: &mut Context<Self>) {
        self.select_tab(at, tab_id.to_owned(), cx);
        self.state.update(cx, |state, cx| {
            state.show_editor_side_bar(EditorRailTab::Explorer, cx);
        });
        self.rail.update(cx, |rail, cx| rail.reveal_active_file(cx));
    }
}
