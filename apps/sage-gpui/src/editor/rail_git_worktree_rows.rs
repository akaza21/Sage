//! The worktree rows of a repository and their menu.

use std::path::Path;

use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, MouseButton, MouseDownEvent, Pixels, Point,
    SharedString, div, prelude::*, px,
};
use gpui_component::{Disableable as _, Icon, IconName};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::project::AgentRailChat;
use sage_domain::repository::RootRepositoryStatus;
use sage_ui_model::HarnessMark;

use crate::agent::{agent_name, binding_brand};
use crate::file_actions::{FileMenu, MenuTarget};
use crate::runtime::ProjectWorktree;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, harness_mark};
use crate::ui::{ContextMenuItem, Labeled as _, copy_and_toast, first_click, ghost_icon_button};

use super::rail::{EditorRail, EditorRailEvent};
use super::rail_git::GitRailState;
use super::rail_git_repositories::{row_icon, row_shell};
use super::rail_git_rows::reveal;

type Cx<'a> = Context<'a, EditorRail>;

impl GitRailState {
    pub(super) fn worktree_row(
        &self,
        shown: &ProjectWorktree,
        root: &RootRepositoryStatus,
        state: &Entity<WorkbenchState>,
        p: SagePalette,
        cx: &mut Cx,
    ) -> AnyElement {
        let worktree = &shown.worktree;
        let id = format!("scm-worktree-{}:{}", root.root_id, worktree.path.display());
        let id = SharedString::from(id);
        let name = shown.name();
        let branch = worktree.branch.as_deref().unwrap_or("no branch");
        let notes = [
            (worktree.locked, "locked"),
            (worktree.missing, "folder is gone"),
        ];
        let notes = notes
            .into_iter()
            .filter_map(|(is_so, note)| is_so.then_some(note));
        let detail = [branch].into_iter().chain(notes).collect::<Vec<_>>();
        let detail = detail.join(" · ");
        let state = state.read(cx);
        let agent = working_chat(shown, state).and_then(|chat| mark_of(chat, state, p));
        let action = if worktree.is_open_here {
            "is open"
        } else {
            "Open"
        };
        let label = match &agent {
            Some((_, works)) => format!("{action} “{name}”, {detail}. {works}"),
            None => format!("{action} “{name}”, {detail}"),
        };
        let icon = if worktree.is_open_here {
            Icon::new(IconName::Check)
        } else {
            Icon::new(IconName::Folder)
        };
        let menu = |root_id: &str| {
            let target = MenuTarget::Worktree {
                root_id: root_id.to_owned(),
                path: worktree.path.clone(),
            };
            move |position: Point<Pixels>, cx: &mut Cx| {
                cx.stop_propagation();
                cx.emit(EditorRailEvent::OpenFileMenu(FileMenu {
                    target: target.clone(),
                    position,
                }));
            }
        };
        let (from_button, from_row) = (menu(&root.root_id), menu(&root.root_id));
        let more = ghost_icon_button(format!("{id}-more"), IconName::Ellipsis, "Worktree Actions")
            .debug_selector(|| "scm-worktree-more".to_owned())
            .disabled(self.busy)
            .on_click(first_click(cx.listener(
                move |_, event: &ClickEvent, _, cx| {
                    from_button(event.position(), cx);
                },
            )));
        let opened = shown.clone();
        let selector = format!("scm-worktree-{name}");
        row_shell(id.clone(), 40.0, p)
            .debug_selector(move || selector)
            .labeled(label)
            .when(worktree.is_open_here, |row| row.bg(p.row_selected))
            .when(!worktree.is_open_here, |row| {
                row.on_click(first_click(cx.listener(move |rail, _, _, cx| {
                    rail.open_worktree(&opened, cx);
                })))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                    from_row(event.position, cx);
                }),
            )
            .child(row_icon(icon, p))
            .child(div().min_w_0().truncate().child(name))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(p.text_muted)
                    .child(detail),
            )
            .child(reveal(more, &id, p))
            .children(agent.map(|(mark, _)| mark))
            .into_any_element()
    }

    pub(super) fn create_worktree_row(
        &self,
        root: &RootRepositoryStatus,
        p: SagePalette,
        cx: &mut Cx,
    ) -> AnyElement {
        let root_id = root.root_id.clone();
        row_shell(format!("scm-worktree-create-{root_id}").into(), 40.0, p)
            .debug_selector(|| "scm-worktree-create".to_owned())
            .labeled("Create Worktree…")
            .text_color(p.accent_text)
            .on_click(first_click(cx.listener(move |rail, _, window, cx| {
                rail.git
                    .ask_to_create_worktree(root_id.clone(), "", window, cx);
            })))
            .child(Icon::new(IconName::Plus).size(px(14.0)).flex_shrink_0())
            .child("Create Worktree…")
            .into_any_element()
    }

    pub(super) fn unread_worktrees_row(
        &self,
        root: &RootRepositoryStatus,
        p: SagePalette,
        cx: &mut Cx,
    ) -> AnyElement {
        let root_id = &root.root_id;
        let why = self.worktrees_error(root_id).unwrap_or_default();
        row_shell(format!("scm-worktree-retry-{root_id}").into(), 40.0, p)
            .labeled(format!("Try again. {why}"))
            .text_color(p.danger)
            .on_click(first_click(cx.listener(|rail, _, _, cx| {
                rail.git.load_worktrees(&rail.state, cx);
            })))
            .child(row_icon(Icon::new(AssetIcon::RefreshCw), p))
            .child(div().min_w_0().truncate().child(why.to_owned()))
            .into_any_element()
    }
}

fn working_chat<'a>(
    shown: &ProjectWorktree,
    state: &'a WorkbenchState,
) -> Option<&'a AgentRailChat> {
    let projects = state.projects.iter();
    let projects = projects.filter(|project| shown.used_by.contains(&project.id));
    let chats = projects.flat_map(|project| &project.rail_chats);
    let mut open = chats.filter(|chat| !state.done_chat_ids.contains(&chat.id));
    let first = open.clone().find(|chat| chat.last_binding_id.is_some());
    open.find(|chat| state.is_chat_busy(&chat.id)).or(first)
}

fn mark_of(
    chat: &AgentRailChat,
    state: &WorkbenchState,
    p: SagePalette,
) -> Option<(AnyElement, String)> {
    let binding = chat.last_binding_id.as_deref()?;
    let agent = agent_name(state, binding).unwrap_or_else(|| binding.to_owned().into());
    let brand = binding_brand(binding, &state.harnesses);
    let mark = HarnessMark::from_harness(brand, &agent, Some(binding));
    let works = format!("{agent}: “{}” works here", state.shown_chat_title(&chat.id));
    Some((harness_mark(&mark, 12.0, &p), works))
}

pub(super) fn worktree_menu(
    rail: &Entity<EditorRail>,
    root_id: &str,
    path: &Path,
    cx: &App,
) -> Option<Vec<Vec<ContextMenuItem>>> {
    let git = &rail.read(cx).git;
    let mut worktrees = git.worktrees(root_id).iter();
    let shown = worktrees.find(|shown| shown.worktree.path == path)?;
    let worktree = &shown.worktree;
    let item = |id, label, run: fn(&mut EditorRail, String, ProjectWorktree, &mut Cx)| {
        let (rail, root_id, shown) = (rail.clone(), root_id.to_owned(), shown.clone());
        ContextMenuItem::new(id, label, move |_, cx| {
            rail.update(cx, |rail, cx| {
                run(rail, root_id.clone(), shown.clone(), cx);
            });
        })
    };
    let open = item(
        "worktree-ctx-open",
        "Open Worktree",
        |rail, _, shown, cx| {
            rail.open_worktree(&shown, cx);
        },
    );
    let thread = item(
        "worktree-ctx-thread",
        "New Thread There",
        |rail, _, shown, cx| {
            rail.start_thread_in_worktree(&shown, cx);
        },
    );
    let copy = item(
        "worktree-ctx-copy",
        "Copy Worktree Path",
        |rail, _, shown, cx| {
            let path: std::path::PathBuf = shown.worktree.path.components().collect();
            copy_and_toast(&rail.state, path.to_string_lossy(), "Copied the path", cx);
        },
    );
    let delete = item(
        "worktree-ctx-delete",
        "Delete Worktree…",
        |rail, root_id, shown, cx| rail.delete_worktree(root_id, shown, false, cx),
    );
    Some(vec![
        vec![
            open.only_if(!worktree.is_open_here && !worktree.missing),
            thread.only_if(!worktree.missing),
        ],
        vec![
            copy,
            delete.only_if(!git.busy && !worktree.is_main && !worktree.is_open_here),
        ],
    ])
}
