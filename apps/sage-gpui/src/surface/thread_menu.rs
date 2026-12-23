use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, FocusHandle, InteractiveElement as _,
    IntoElement as _, KeyDownEvent, ParentElement as _, Pixels, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::VirtualListScrollHandle;
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_store::ListedThread;

use crate::agent::{
    archive_chat_with_undo, mark_chat_unread_action, open_chat_to_side_in_project, toggle_pin_chat,
};
use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverPlacement, clamp_popover_rect, popover_surface,
    render_anchored_popover,
};
use crate::shell::display_chat_title;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;
use crate::ui::{MenuRow, copy_and_toast};

pub(super) const MENU_W: f32 = 212.0;
pub(super) const MENU_ROW_H: f32 = 30.0;
pub(super) const MENU_EDGE: f32 = 12.0;
pub(super) const THREAD_MENU_SIZE: (f32, f32) = (MENU_W, 7.0 * MENU_ROW_H + MENU_EDGE);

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

type ThreadCommand = fn(&Entity<WorkbenchState>, &ListedThread, &mut App);

pub(super) struct PageMenu<'a, V> {
    pub(super) id: String,
    pub(super) anchor: PopoverAnchor,
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) page: &'a BoundsCell,
    pub(super) focus: &'a FocusHandle,
    pub(super) close: fn(&mut V, &mut Context<V>) -> bool,
}

impl<V: 'static> PageMenu<'_, V> {
    pub(super) fn render(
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

pub(super) fn thread_menu<V: 'static>(
    thread: &ListedThread,
    state: &Entity<WorkbenchState>,
    close: fn(&mut V, &mut Context<V>) -> bool,
    palette: &SagePalette,
    cx: &Context<V>,
) -> Div {
    let snap = state.read(cx);
    let has_sibling = snap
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
    let commands: [(&str, AssetIcon, &str, ThreadCommand); 7] = [
        (
            "open",
            AssetIcon::ArrowUpRight,
            "Open in Agent",
            open_in_agent,
        ),
        (
            "side",
            AssetIcon::PanelRightOpen,
            "Open to the side",
            |state, thread, cx| {
                open_chat_to_side_in_project(state, &thread.project_id, &thread.thread_id, cx);
            },
        ),
        ("pin", pin_icon, pin, toggle_pin),
        (done_name, done_icon, done, |state, thread, cx| {
            toggle_done(state, &thread.thread_id, cx);
        }),
        (
            "unread",
            AssetIcon::MessageSquare,
            "Mark as unread",
            |state, thread, cx| {
                mark_chat_unread_action(state, &thread.thread_id, cx);
            },
        ),
        (
            "copy",
            AssetIcon::Copy,
            "Copy title",
            |state, thread, cx| {
                copy_and_toast(
                    state,
                    display_chat_title(&thread.title),
                    "Title copied.",
                    cx,
                );
            },
        ),
        (
            "archive",
            AssetIcon::Archive,
            "Archive",
            |state, thread, cx| {
                let title = display_chat_title(&thread.title);
                archive_chat_with_undo(state, &thread.project_id, &thread.thread_id, &title, cx);
            },
        ),
    ];
    let rows = commands
        .into_iter()
        .filter(|(name, ..)| has_sibling || *name != "side")
        .enumerate()
        .map(|(order, (name, icon, label, run))| {
            let (state, thread) = (state.clone(), thread.clone());
            let row = MenuRow::new(format!("threads-menu-{name}"), label).icon(icon);
            menu_item(row, order, palette, cx, move |this: &mut V, cx| {
                close(this, cx);
                run(&state, &thread, cx);
            })
        });
    popover_surface(palette).w(px(MENU_W)).children(rows)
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
