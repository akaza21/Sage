use gpui::{AnyElement, App, Context, Entity, Window};
use sage_domain::resource::ResourceRef;

use crate::editor::{CutFile, DeleteEntry, OpenToTheSide, PasteFile, RenameFile};
use crate::file_actions::{MenuTarget, system_file_rows};
use crate::shell::keys_of;
use crate::state::{EditorRailTab, EditorSideAt, SideCommand, WorkbenchState};
use crate::ui::{ContextMenu, ContextMenuItem, copy_and_toast};

use super::EditorView;
use super::rail::{EditorRail, project_and_runtime};
use super::rail_activity::activity_bar_menu;
use super::rail_git_worktree_rows::worktree_menu;

const MENU_ID: &str = "editor-file-ctx";
const MENU_WIDTH: f32 = 260.0;

#[derive(Clone, Copy)]
enum ClosedTabs {
    Others,
    ToTheRight,
    Saved,
    All,
}

fn copy_rows(
    state: &Entity<WorkbenchState>,
    project_id: &str,
    resource: &ResourceRef,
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
        let runtime = path_state.read(cx).runtime.clone();
        if let Some(root) = runtime.project_root_path(&project_id, &file.root_id) {
            let path: std::path::PathBuf = root.join(&file.relative_path).components().collect();
            copy_and_toast(&path_state, path.to_string_lossy(), "Copied the path", cx);
        }
    });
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
        let view = cx.entity();
        let palette = self.state.read(cx).palette();
        let menu = ContextMenu {
            id: MENU_ID,
            width: MENU_WIDTH,
            groups,
            at: menu.position,
            host_bounds: &self.root_bounds,
        };
        let close = move |cx: &mut App| {
            view.update(cx, |this, cx| {
                if this.file_menu.take().is_some() {
                    cx.notify();
                }
            });
        };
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
                }),
                in_rail("file-ctx-open-beside", "Open to the Side", |rail, _, cx| {
                    rail.explorer.open_selected_beside(&rail.state, cx);
                })
                .keys(keys_of(&OpenToTheSide, cx)),
                in_rail("file-ctx-open-changes", "Open Changes", |rail, file, cx| {
                    rail.state
                        .update(cx, |state, cx| state.open_diff_tab(file.clone(), cx));
                })
                .only_if(is_changed),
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
        let mut editing = Vec::new();
        if !is_dir {
            editing.push(
                in_rail("file-ctx-cut", "Cut", |rail, _, cx| {
                    rail.explorer.cut_selected(cx)
                })
                .keys(keys_of(&CutFile, cx)),
            );
        }
        let has_cut_file = self.rail.read(cx).explorer.cut_file.is_some();
        editing.push(
            in_rail("file-ctx-paste", "Paste", |rail, _, cx| {
                rail.explorer.paste(&rail.state, cx);
            })
            .keys(keys_of(&PasteFile, cx))
            .only_if(has_cut_file),
        );
        if !is_dir {
            editing.push(
                in_rail("file-ctx-rename", "Rename…", |rail, file, cx| {
                    let path = &file.relative_path;
                    let name = path.rsplit('/').next().unwrap_or(path).to_owned();
                    rail.explorer.start_rename(file.clone(), name, cx);
                })
                .keys(keys_of(&RenameFile, cx)),
            );
        }
        if !is_root {
            editing.push(
                in_rail("file-ctx-trash", "Delete", |rail, entry, cx| {
                    let is_dir = rail.explorer.tree.is_dir(entry);
                    rail.explorer
                        .request_trash(&rail.state, entry.clone(), is_dir, cx);
                })
                .keys(keys_of(&DeleteEntry, cx)),
            );
        }
        Some(vec![
            opening,
            system_file_rows(state, &project_id, resource, is_dir),
            copy_rows(state, &project_id, resource),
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
        let closing = vec![
            in_view("tab-ctx-close", "Close", |view, at, tab_id, cx| {
                view.request_close_tabs(at, vec![tab_id.to_owned()], cx);
            }),
            in_view(
                "tab-ctx-close-others",
                "Close Others",
                |view, at, id, cx| {
                    view.close_tabs_like(ClosedTabs::Others, at, id, cx);
                },
            )
            .only_if(side.tabs.len() > 1),
            in_view(
                "tab-ctx-close-right",
                "Close to the Right",
                |view, at, id, cx| {
                    view.close_tabs_like(ClosedTabs::ToTheRight, at, id, cx);
                },
            )
            .only_if(index + 1 < side.tabs.len()),
            in_view("tab-ctx-close-saved", "Close Saved", |view, at, id, cx| {
                view.close_tabs_like(ClosedTabs::Saved, at, id, cx);
            }),
            in_view("tab-ctx-close-all", "Close All", |view, at, id, cx| {
                view.close_tabs_like(ClosedTabs::All, at, id, cx);
            }),
        ];
        let moving = if has_two {
            vec![in_view(
                "tab-ctx-move",
                match at {
                    EditorSideAt::Left => "Move to the Right Side",
                    EditorSideAt::Right => "Move to the Left Side",
                },
                |view, at, id, cx| {
                    let command = match at {
                        EditorSideAt::Left => SideCommand::MoveTabRight,
                        EditorSideAt::Right => SideCommand::MoveTabLeft,
                    };
                    view.run_on_tab(command, at, id, cx);
                },
            )]
        } else {
            vec![
                in_view("tab-ctx-split", "Split Right", |view, at, id, cx| {
                    view.run_on_tab(SideCommand::SplitRight, at, id, cx);
                })
                .only_if(side.tabs.len() > 1 || !side.tabs[index].kind.exists_once()),
                in_view(
                    "tab-ctx-move",
                    "Split and Move Right",
                    |view, at, id, cx| {
                        view.run_on_tab(SideCommand::MoveTabRight, at, id, cx);
                    },
                )
                .only_if(side.tabs.len() > 1),
            ]
        };
        let mut groups = vec![closing];
        if let Some((project_id, file)) = side.tabs[index].kind.project_resource() {
            let mut paths = copy_rows(&self.state, project_id, file);
            paths.push(in_view(
                "tab-ctx-reveal",
                "Reveal in Explorer",
                |view, at, id, cx| view.reveal_in_explorer(at, id, cx),
            ));
            groups.push(paths);
            groups.push(system_file_rows(&self.state, project_id, file, false));
        }
        groups.push(moving);
        Some(groups)
    }

    fn close_tabs_like(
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
