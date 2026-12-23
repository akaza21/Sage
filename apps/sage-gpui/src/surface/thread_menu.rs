use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, RenderOnce,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{IconName, Sizable as _, VirtualListScrollHandle, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::ListedThread;
use sage_domain::chat::WorkbenchWindowMode;

use crate::agent::{
    archive_chat_with_undo, mark_chat_unread_action, open_chat_to_side_in_project, toggle_pin_chat,
};
use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverPlacement, clamp_popover_rect, popover_surface,
    render_anchored_popover,
};
use crate::shell::display_chat_title;
use crate::state::{WorkbenchState, prompt_open_project_folder};
use crate::theme::SagePalette;
use crate::ui::{MenuRow, copy_and_toast, menu_caption, menu_separator};

pub(super) const MENU_W: f32 = 212.0;
pub(super) const MENU_ROW_H: f32 = 30.0;
pub(super) const MENU_EDGE: f32 = 12.0;
pub(crate) const THREAD_MENU_SIZE: (f32, f32) = (MENU_W, 9.0 * MENU_ROW_H + MENU_EDGE);
const PROJECTS_H: f32 = 7.0 * MENU_ROW_H;
const MAX_PROJECTS: usize = 64;

pub(super) fn asks_for_menu(event: &KeyDownEvent) -> bool {
    let pressed = &event.keystroke;
    pressed.key == "menu" || (pressed.key == "f10" && pressed.modifiers.shift)
}

pub(super) fn anchor_under_row(
    scroll: &VirtualListScrollHandle,
    bottom: Pixels,
    height: Pixels,
) -> PopoverAnchor {
    let view = scroll.bounds();
    anchor_in_view(view, view.top() + scroll.offset().y + bottom, height)
}

pub(super) fn anchor_in_view(
    view: Bounds<Pixels>,
    bottom: Pixels,
    height: Pixels,
) -> PopoverAnchor {
    let y = bottom.max(view.top() + height).min(view.bottom());
    PopoverAnchor::Cursor(f32::from(view.center().x), f32::from(y))
}

pub(crate) struct PageMenu<'a, V> {
    pub(crate) id: String,
    pub(crate) anchor: PopoverAnchor,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) page: &'a BoundsCell,
    pub(crate) focus: &'a FocusHandle,
    pub(crate) close: fn(&mut V, &mut Context<V>) -> bool,
}

impl<V: 'static> PageMenu<'_, V> {
    pub(crate) fn render(
        self,
        content: Div,
        window: &Window,
        cx: &mut Context<V>,
    ) -> Option<AnyElement> {
        let page = self.page.get()?;
        let viewport = window.viewport_size();
        let placed = clamp_popover_rect(PopoverPlacement {
            anchor: self.anchor,
            width: self.width,
            height: self.height,
            viewport_w: f32::from(viewport.width),
            viewport_h: f32::from(viewport.height),
            container_origin: (f32::from(page.origin.x), f32::from(page.origin.y)),
            min_left: 8.0,
            prefer_below: true,
            center_horizontally: false,
            gap_above: 4.0,
            gap_below: 4.0,
        });
        let (view, close, menu) = (cx.weak_entity(), self.close, self.focus.clone());
        Some(render_anchored_popover(
            self.id,
            div().absolute().left(px(placed.left)).top(px(placed.top)),
            content
                .track_focus(self.focus)
                .tab_group()
                .on_key_down(move |event, window, cx| {
                    let before = window.focused(cx);
                    match event.keystroke.key.as_str() {
                        "down" => window.focus_next(cx),
                        "up" if menu.is_focused(window) => focus_last_row(&menu, window, cx),
                        "up" => window.focus_prev(cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                    if let Some(before) = before.filter(|_| !menu.contains_focused(window, cx)) {
                        window.focus(&before, cx);
                    }
                })
                .into_any_element(),
            move |cx: &mut App| view.update(cx, close).unwrap_or(false),
            cx,
        ))
    }
}

fn focus_last_row(menu: &FocusHandle, window: &mut Window, cx: &mut App) {
    window.focus_next(cx);
    let first = window.focused(cx);
    let mut last = first.clone();
    while menu.contains_focused(window, cx) {
        last = window.focused(cx);
        window.focus_next(cx);
        if window.focused(cx) == first {
            break;
        }
    }
    if let Some(last) = last {
        window.focus(&last, cx);
    }
}

#[derive(Default)]
enum Step {
    #[default]
    Commands,
    Rename {
        name: Entity<InputState>,
        _saved: Subscription,
    },
    Move,
}

#[derive(Clone, Copy)]
enum Command {
    Run(fn(&Entity<WorkbenchState>, &ListedThread, &mut App)),
    Rename,
    Move { allowed: bool },
}

#[derive(IntoElement)]
struct ThreadMenu {
    thread: ListedThread,
    state: Entity<WorkbenchState>,
    focus: FocusHandle,
    last_command: Option<Stateful<Div>>,
    close: Rc<dyn Fn(&mut App)>,
}

pub(crate) fn thread_menu<V: 'static>(
    thread: &ListedThread,
    state: &Entity<WorkbenchState>,
    focus: &FocusHandle,
    close: fn(&mut V, &mut Context<V>) -> bool,
    last_command: Option<Stateful<Div>>,
    palette: &SagePalette,
    cx: &Context<V>,
) -> Div {
    let view = cx.weak_entity();
    popover_surface(palette).w(px(MENU_W)).child(ThreadMenu {
        thread: thread.clone(),
        state: state.clone(),
        focus: focus.clone(),
        last_command,
        close: Rc::new(move |cx| {
            let _ = view.update(cx, close);
        }),
    })
}

impl RenderOnce for ThreadMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = SharedString::from(format!("thread-menu-{}", self.thread.thread_id));
        let step = window.use_keyed_state(id, cx, |_, _| Step::default());
        match step.read(cx) {
            Step::Commands => self.render_commands(&step, cx),
            Step::Rename { name, .. } => self.render_rename(name, cx),
            Step::Move => self.render_projects(&step, cx),
        }
    }
}

impl ThreadMenu {
    fn commands(&self, cx: &App) -> Vec<(&'static str, AssetIcon, &'static str, Command)> {
        let (snap, thread) = (self.state.read(cx), &self.thread);
        let in_agent = snap.window_mode == WorkbenchWindowMode::Agent;
        let on_screen = in_agent && snap.visible_chat_ids().contains(&thread.thread_id);
        let can_open_beside = !on_screen
            && snap
                .all_chat_containers()
                .any(|project| project.id == thread.project_id && project.rail_chats.len() > 1);
        let (pin_icon, pin) = if thread.pinned {
            (AssetIcon::PinOff, "Unpin")
        } else {
            (AssetIcon::Pin, "Pin")
        };
        let (done_name, done_icon, done) = if snap.done_chat_ids.contains(&thread.thread_id) {
            ("reopen", AssetIcon::Undo2, "Reopen")
        } else {
            ("done", AssetIcon::CircleCheck, "Mark as done")
        };
        let row = snap.thread_of_chat(&thread.thread_id);
        let is_side_thread = row.is_some_and(|row| row.thread.thread_id != thread.thread_id);
        let has_run = thread.binding_id.is_some()
            || row.is_some_and(|row| row.side_chat_has_run(&thread.thread_id));
        let allowed = !has_run || thread.project_name.is_none();
        let move_label = if allowed {
            "Move to project"
        } else {
            "Can’t move once it has run"
        };
        let run = Command::Run;
        let mut commands = vec![
            if in_agent {
                (
                    "continue",
                    AssetIcon::ArrowUpRight,
                    "Continue in Surface",
                    run(|state, thread, cx| {
                        state.update(cx, |state, cx| {
                            state.continue_in_surface(&thread.thread_id, cx);
                        });
                    }),
                )
            } else {
                (
                    "open",
                    AssetIcon::ArrowUpRight,
                    "Open in Agent",
                    run(open_in_agent),
                )
            },
            (
                "side",
                AssetIcon::PanelRightOpen,
                "Open to the side",
                run(open_to_the_side),
            ),
            ("pin", pin_icon, pin, run(toggle_pin)),
            (
                done_name,
                done_icon,
                done,
                run(|state, thread, cx| {
                    toggle_done(state, &thread.thread_id, cx);
                }),
            ),
            (
                "unread",
                AssetIcon::MessageSquare,
                "Mark as unread",
                run(|state, thread, cx| {
                    mark_chat_unread_action(state, &thread.thread_id, cx);
                }),
            ),
            ("rename", AssetIcon::Pencil, "Rename…", Command::Rename),
            (
                "move",
                AssetIcon::FolderInput,
                move_label,
                Command::Move { allowed },
            ),
            ("copy", AssetIcon::Copy, "Copy title", run(copy_title)),
            ("archive", AssetIcon::Archive, "Archive", run(archive)),
        ];
        commands.retain(|(name, ..)| match *name {
            "side" => can_open_beside,
            "pin" | "done" | "reopen" => !is_side_thread,
            _ => true,
        });
        commands
    }

    fn render_commands(self, step: &Entity<Step>, cx: &App) -> Div {
        let palette = self.state.read(cx).palette();
        let rows = self.commands(cx).into_iter().enumerate();
        let rows = rows.map(|(order, (name, icon, label, command))| {
            let row = MenuRow::new(format!("threads-menu-{name}"), label)
                .icon(icon)
                .submenu(matches!(command, Command::Move { allowed: true }));
            if matches!(command, Command::Move { allowed: false }) {
                return row.disabled(true).build(&palette);
            }
            let (state, thread) = (self.state.clone(), self.thread.clone());
            let (step, focus, close) = (step.clone(), self.focus.clone(), self.close.clone());
            row.build_focusable(order, &palette)
                .on_click(move |_, window, cx| match command {
                    Command::Run(run) => {
                        close(cx);
                        run(&state, &thread, cx);
                    }
                    Command::Rename => {
                        let rename = rename_step(&state, &thread, &close, window, cx);
                        set_step(&step, rename, cx);
                    }
                    Command::Move { .. } => {
                        window.focus(&focus, cx);
                        set_step(&step, Step::Move, cx);
                    }
                })
        });
        v_flex().children(rows).children(self.last_command)
    }

    fn render_rename(&self, name: &Entity<InputState>, cx: &App) -> Div {
        let palette = self.state.read(cx).palette();
        v_flex()
            .gap(px(4.0))
            .child(menu_caption("Rename · Enter to save", &palette))
            .child(
                div()
                    .debug_selector(|| "threads-menu-name".to_owned())
                    .child(Input::new(name).small()),
            )
    }

    fn render_projects(self, step: &Entity<Step>, cx: &App) -> Div {
        let snap = self.state.read(cx);
        let palette = snap.palette();
        let step = step.clone();
        let back = MenuRow::new("threads-menu-back", "Move to project")
            .icon(IconName::ChevronLeft)
            .build_focusable(0, &palette)
            .on_click(move |_, window, cx| {
                window.focus(&self.focus, cx);
                set_step(&step, Step::Commands, cx);
            });
        let list = v_flex().child(back).child(menu_separator(&palette));
        if snap.projects.is_empty() {
            let (state, close) = (self.state.clone(), self.close.clone());
            return list
                .child(menu_caption("No projects yet.", &palette))
                .child(
                    MenuRow::new("threads-menu-open-folder", "Open project folder…")
                        .icon(IconName::FolderOpen)
                        .build_focusable(1, &palette)
                        .on_click(move |_, _, cx| {
                            close(cx);
                            prompt_open_project_folder(state.clone(), cx);
                        }),
                );
        }
        let projects = snap.projects.iter().take(MAX_PROJECTS).enumerate();
        let projects = projects.map(|(order, project)| {
            let is_here = project.id == self.thread.project_id;
            let row = MenuRow::new(format!("threads-move-{}", project.id), project.name.clone())
                .icon(IconName::Folder)
                .checked(is_here)
                .disabled(is_here);
            if is_here {
                return row.build(&palette);
            }
            let (state, thread) = (self.state.clone(), self.thread.clone());
            let (close, to) = (
                self.close.clone(),
                (project.id.clone(), project.name.clone()),
            );
            row.build_focusable(order + 1, &palette)
                .on_click(move |_, _, cx| {
                    close(cx);
                    state.update(cx, |state, cx| {
                        state.move_thread(&thread.project_id, &to.0, &to.1, &thread.thread_id, cx);
                    });
                })
        });
        list.child(
            v_flex()
                .id("threads-move-projects")
                .max_h(px(PROJECTS_H))
                .overflow_y_scrollbar()
                .children(projects),
        )
    }
}

fn set_step(step: &Entity<Step>, next: Step, cx: &mut App) {
    step.update(cx, |step, cx| {
        *step = next;
        cx.notify();
    });
}

fn rename_step(
    state: &Entity<WorkbenchState>,
    thread: &ListedThread,
    close: &Rc<dyn Fn(&mut App)>,
    window: &mut Window,
    cx: &mut App,
) -> Step {
    let title = display_chat_title(&thread.title);
    let whole = 0..title.len();
    let name = cx.new(|cx| InputState::new(window, cx).default_value(title));
    name.update(cx, |name, cx| {
        name.focus(window, cx);
        name.set_selected_range(whole, cx);
    });
    let (state, thread, close) = (state.clone(), thread.clone(), close.clone());
    let _saved = cx.subscribe(&name, move |name, event: &InputEvent, cx| {
        if let InputEvent::PressEnter { .. } = event {
            let title = name.read(cx).value();
            close(cx);
            state.update(cx, |state, cx| {
                state.rename_thread(&thread.project_id, &thread.thread_id, &title, cx);
            });
        }
    });
    Step::Rename { name, _saved }
}

fn open_to_the_side(state: &Entity<WorkbenchState>, thread: &ListedThread, cx: &mut App) {
    open_chat_to_side_in_project(state, &thread.project_id, &thread.thread_id, cx);
}

fn copy_title(state: &Entity<WorkbenchState>, thread: &ListedThread, cx: &mut App) {
    copy_and_toast(
        state,
        display_chat_title(&thread.title),
        "Title copied.",
        cx,
    );
}

fn archive(state: &Entity<WorkbenchState>, thread: &ListedThread, cx: &mut App) {
    let title = display_chat_title(&thread.title);
    archive_chat_with_undo(state, &thread.project_id, &thread.thread_id, &title, cx);
}

pub(super) fn open_in_agent(state: &Entity<WorkbenchState>, thread: &ListedThread, cx: &mut App) {
    state.update(cx, |state, cx| {
        state.open_chat_in_agent(&thread.project_id, thread.thread_id.clone(), cx);
    });
}

pub(super) fn toggle_pin(state: &Entity<WorkbenchState>, thread: &ListedThread, cx: &mut App) {
    toggle_pin_chat(state, &thread.project_id, &thread.thread_id, cx);
}

pub(super) fn toggle_done(state: &Entity<WorkbenchState>, thread_id: &str, cx: &mut App) {
    state.update(cx, |state, cx| {
        let done = state.done_chat_ids.contains(thread_id);
        state.set_done(thread_id, !done, cx);
    });
}

pub(super) fn menu_item<V: 'static>(
    row: MenuRow,
    order: usize,
    palette: &SagePalette,
    cx: &Context<V>,
    run: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Stateful<Div> {
    row.build_focusable(order, palette)
        .on_click(cx.listener(move |this, _, _, cx| run(this, cx)))
}
