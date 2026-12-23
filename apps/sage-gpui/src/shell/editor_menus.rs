mod items;

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Render, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
    transparent_black,
};
use gpui_component::{Icon, IconName, h_flex};

use self::items::{Contents, MenuItem, Run, TITLES};
use crate::editor::EditorView;
use crate::popover::{
    BoundsCell, PopoverDismissRegistry, PopoverPlacement, anchor_from_button_bounds,
    bounds_tracker, clamp_popover_rect, render_anchored_popover,
};
use crate::state::WorkbenchState;
use crate::terminal::TerminalDock;
use crate::theme::SagePalette;
use crate::ui::{Labeled as _, MenuRow, context_menu_separator, context_menu_surface};

const POPOVER: &str = "editor-menu";
const MENU_WIDTH: f32 = 260.0;
const TITLES_WIDTH: f32 = 160.0;
const ROW_HEIGHT: f32 = 24.0;
const SEPARATOR_HEIGHT: f32 = 11.0;
pub(super) const ALL_TITLES_VIEWPORT: f32 = 1240.0;

struct Level {
    items: Rc<[MenuItem]>,
    at: Option<usize>,
    top: f32,
}

impl Level {
    fn new(items: Rc<[MenuItem]>, top: f32, picks_first: bool) -> Self {
        let at = picks_first
            .then(|| items.iter().position(MenuItem::is_enabled))
            .flatten();
        Self { items, at, top }
    }

    fn height_above(&self, index: usize) -> f32 {
        let height = |item: &MenuItem| match item {
            MenuItem::Separator => SEPARATOR_HEIGHT,
            MenuItem::Row { .. } => ROW_HEIGHT,
        };
        self.items.iter().take(index).map(height).sum()
    }

    fn step(&mut self, down: bool) {
        let count = self.items.len();
        let start = self.at.unwrap_or(if down { count - 1 } else { 0 });
        self.at = (1..=count)
            .map(|step| (start + if down { step } else { count - step }) % count)
            .find(|index| self.items[*index].is_enabled());
    }

    fn submenu(&self, index: usize, picks_first: bool) -> Option<Self> {
        match self.items.get(index)? {
            MenuItem::Row {
                enabled: true,
                run: Run::Submenu(items),
                ..
            } => Some(Self::new(
                items.clone(),
                self.top + self.height_above(index),
                picks_first,
            )),
            _ => None,
        }
    }
}

struct OpenMenu {
    title: Option<usize>,
    levels: Vec<Level>,
}

pub(super) struct EditorMenus {
    state: Entity<WorkbenchState>,
    editor: Entity<EditorView>,
    terminal: Entity<TerminalDock>,
    open: Option<OpenMenu>,
    focus: FocusHandle,
    focus_before: Option<FocusHandle>,
    bar: BoundsCell,
    buttons: [BoundsCell; TITLES.len()],
}

impl EditorMenus {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        editor: Entity<EditorView>,
        terminal: Entity<TerminalDock>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            state,
            editor,
            terminal,
            open: None,
            focus: cx.focus_handle(),
            focus_before: None,
            bar: BoundsCell::default(),
            buttons: Default::default(),
        }
    }

    pub(super) fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.close(cx) {
            let title = shows_all_titles(window).then_some(0);
            self.open(title, true, window, cx);
        }
    }

    fn open(
        &mut self,
        title: Option<usize>,
        picks_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open.is_none() {
            self.focus_before = window.focused(cx);
        }
        let contents = Contents {
            state: &self.state,
            editor: &self.editor,
            terminal: &self.terminal,
            targets: [
                self.focus_before.clone(),
                self.editor.read(cx).code_focus(cx),
                self.state.read(cx).root_focus_handle.clone(),
            ],
            window,
            cx,
        };
        let items = match title {
            Some(title) => contents.of(title),
            None => TITLES
                .iter()
                .enumerate()
                .map(|(title, name)| MenuItem::submenu(*name, contents.of(title)))
                .collect(),
        };
        self.open = Some(OpenMenu {
            title,
            levels: vec![Level::new(items, 0.0, picks_first)],
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) -> bool {
        PopoverDismissRegistry::unregister(POPOVER, cx);
        cx.notify();
        self.open.take().is_some()
    }

    fn give_focus_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_none()
            && let Some(before) = self.focus_before.take()
            && self.focus.is_focused(window)
        {
            window.focus(&before, cx);
        }
    }

    fn point_at(&mut self, depth: usize, index: usize, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        if open
            .levels
            .get(depth)
            .is_none_or(|level| level.at == Some(index))
        {
            return;
        }
        open.levels.truncate(depth + 1);
        let level = &mut open.levels[depth];
        level.at = Some(index);
        let submenu = level.submenu(index, false);
        open.levels.extend(submenu);
        cx.notify();
    }

    fn activate(
        &mut self,
        depth: usize,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(level) = open.levels.get(depth) else {
            return;
        };
        if let Some(submenu) = level.submenu(index, true) {
            open.levels.truncate(depth + 1);
            open.levels.push(submenu);
            return cx.notify();
        }
        let Some(MenuItem::Row {
            enabled: true,
            run: Run::Command(run),
            ..
        }) = level.items.get(index)
        else {
            return;
        };
        let run = run.clone();
        self.close(cx);
        self.give_focus_back(window, cx);
        window.defer(cx, move |window, cx| run(window, cx));
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = &mut self.open else {
            return;
        };
        let depth = open.levels.len() - 1;
        let level = &mut open.levels[depth];
        let at = level.at;
        let beside = |step: usize| Some((open.title? + step) % TITLES.len());
        match event.keystroke.key.as_str() {
            key @ ("down" | "up") => level.step(key == "down"),
            "enter" | "space" => {
                if let Some(index) = at {
                    self.activate(depth, index, window, cx);
                }
            }
            "right" => match at.and_then(|index| level.submenu(index, true)) {
                Some(submenu) => open.levels.push(submenu),
                None => {
                    if let Some(next) = beside(1) {
                        self.open(Some(next), true, window, cx);
                    }
                }
            },
            "left" if depth > 0 => open.levels.truncate(depth),
            "left" => {
                if let Some(previous) = beside(TITLES.len() - 1) {
                    self.open(Some(previous), true, window, cx);
                }
            }
            "tab" => {
                self.close(cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn render_button(
        &self,
        title: Option<usize>,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let index = title.unwrap_or(0);
        let is_open = self.open.as_ref().is_some_and(|open| open.title == title);
        let name = title.map_or("all", |title| TITLES[title]).to_lowercase();
        let id = SharedString::from(format!("editor-menu-{name}"));
        let selector = id.clone();
        let button = h_flex()
            .id(id)
            .debug_selector(move || selector.to_string())
            .relative()
            .role(Role::MenuItem)
            .aria_expanded(is_open)
            .tab_index(0)
            .h(px(ROW_HEIGHT))
            .px(px(8.0))
            .flex_shrink_0()
            .rounded(px(5.0))
            .border_1()
            .border_color(transparent_black())
            .focus_visible(move |style| style.border_color(palette.accent))
            .text_size(px(13.0))
            .text_color(palette.text_secondary)
            .cursor_pointer()
            .hover(|style| {
                style
                    .bg(palette.row_selected)
                    .text_color(palette.text_primary)
            })
            .when(is_open, |button| {
                button
                    .bg(palette.row_selected)
                    .text_color(palette.text_primary)
            })
            .child(bounds_tracker(self.buttons[index].clone()))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_hover(cx.listener(move |this, hovered, window, cx| {
                if *hovered && this.open.as_ref().is_some_and(|open| open.title != title) {
                    this.open(title, false, window, cx);
                }
            }))
            .on_click(
                cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                    let is_open = this.open.is_some();
                    if PopoverDismissRegistry::should_open_on_toggle(POPOVER, is_open, window, cx) {
                        this.open(title, event.is_keyboard(), window, cx);
                    } else {
                        this.close(cx);
                    }
                }),
            );
        match title {
            Some(title) => button.child(TITLES[title]),
            None => button
                .labeled("Application menu")
                .child(Icon::new(IconName::Menu).size(px(16.0))),
        }
    }

    fn render_level(
        &self,
        depth: usize,
        level: &Level,
        width: f32,
        palette: SagePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = level.items.iter().enumerate().map(|(index, item)| {
            let MenuItem::Row {
                label,
                keys,
                enabled,
                checked,
                run,
            } = item
            else {
                return context_menu_separator(&palette).into_any_element();
            };
            let row = MenuRow::new(format!("editor-menu-{label}"), label.clone())
                .disabled(!enabled)
                .submenu(matches!(run, Run::Submenu(_)));
            let row = match checked {
                Some(true) => row.checked(true).icon(IconName::Check),
                Some(false) => row.checked(false),
                None => row,
            };
            let row = match keys {
                Some(keys) => row.shortcut(keys.clone()),
                None => row,
            };
            row.build_compact(&palette)
                .when(level.at == Some(index), |row| row.bg(palette.row_pressed))
                .on_hover(cx.listener(move |this, hovered, _, cx| {
                    if *hovered {
                        this.point_at(depth, index, cx);
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate(depth, index, window, cx);
                }))
                .into_any_element()
        });
        context_menu_surface(&palette)
            .id(("editor-menu-level", depth))
            .role(Role::Menu)
            .w(px(width))
            .mt(px(level.top))
            .when(depth > 0, |menu| menu.ml(px(-5.0)))
            .children(rows)
    }

    fn render_open(
        &self,
        palette: SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.open.as_ref()?;
        let width = |depth| match open.title {
            None if depth == 0 => TITLES_WIDTH,
            _ => MENU_WIDTH,
        };
        let bar = self.bar.get()?.origin;
        let viewport = window.viewport_size();
        let bottom = |level: &Level| level.top + level.height_above(level.items.len()) + 10.0;
        let placed = clamp_popover_rect(PopoverPlacement {
            anchor: anchor_from_button_bounds(&self.buttons[open.title.unwrap_or(0)], bar),
            width: (0..open.levels.len()).map(width).sum(),
            height: open.levels.iter().map(bottom).fold(0.0, f32::max),
            viewport_w: f32::from(viewport.width),
            viewport_h: f32::from(viewport.height),
            container_origin: (f32::from(bar.x), f32::from(bar.y)),
            min_left: -f32::from(bar.x),
            prefer_below: true,
            center_horizontally: false,
            gap_above: 0.0,
            gap_below: 2.0,
        });
        let levels = open.levels.iter().enumerate();
        let levels: Vec<_> = levels
            .map(|(depth, level)| self.render_level(depth, level, width(depth), palette, cx))
            .collect();
        let content = h_flex()
            .items_start()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close(cx);
                }),
            )
            .children(levels);
        let view = cx.weak_entity();
        Some(render_anchored_popover(
            POPOVER,
            div().absolute().left(px(placed.left)).top(px(placed.top)),
            content.into_any_element(),
            move |cx: &mut App| view.update(cx, Self::close).unwrap_or(false),
            cx,
        ))
    }
}

fn shows_all_titles(window: &Window) -> bool {
    f32::from(window.viewport_size().width) >= ALL_TITLES_VIEWPORT
}

impl Render for EditorMenus {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.give_focus_back(window, cx);
        let palette = self.state.read(cx).palette();
        let titles = if shows_all_titles(window) {
            (0..TITLES.len()).map(Some).collect()
        } else {
            vec![None]
        };
        let buttons: Vec<_> = titles
            .into_iter()
            .map(|title| self.render_button(title, palette, cx))
            .collect();
        h_flex()
            .relative()
            .flex_shrink_0()
            .id("editor-menu-bar")
            .role(Role::MenuBar)
            .child(bounds_tracker(self.bar.clone()))
            .children(buttons)
            .children(self.render_open(palette, window, cx))
    }
}
