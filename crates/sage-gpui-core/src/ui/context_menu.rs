use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Context, Div, Entity, FocusHandle, Keystroke,
    MouseButton, Role, SharedString, Stateful, Subscription, Window, prelude::*, px,
};
use gpui_component::{Icon, h_flex};

use crate::popover::{PopoverAnchor, PopoverDismissRegistry, render_popover_at};
use crate::theme::SagePalette;

use super::{MenuRow, context_menu_separator, context_menu_surface, first_click, menu_width};

const ROW_HEIGHT: f32 = 24.0;
const SEPARATOR_HEIGHT: f32 = 11.0;
const MIN_WIDTH: f32 = 200.0;
const CHARACTER_WIDTH: f32 = 7.0;
const ROOM_AROUND_TEXT: f32 = 64.0;
const SUBMENU_OVERLAP: f32 = 5.0;
const WINDOW_MARGIN: f32 = 8.0;

type Command = Rc<dyn Fn(&mut Window, &mut App)>;
type Close = Rc<dyn Fn(&mut App) -> bool>;
type Beside = Rc<dyn Fn(bool, &mut Window, &mut App)>;
type Groups = Rc<[Vec<ContextMenuItem>]>;

#[derive(Clone)]
enum Run {
    Command(Command),
    Submenu(Groups),
}

#[derive(Clone)]
pub struct ContextMenuItem {
    row: MenuRow,
    run: Run,
}

impl ContextMenuItem {
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            row: MenuRow::new(id, label),
            run: Run::Command(Rc::new(run)),
        }
    }

    pub fn submenu(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        groups: Vec<Vec<Self>>,
    ) -> Self {
        let is_empty = groups.iter().all(Vec::is_empty);
        Self {
            row: MenuRow::new(id, label).submenu(true).disabled(is_empty),
            run: Run::Submenu(groups.into()),
        }
    }

    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.row = self.row.shortcut(keys);
        self
    }

    pub fn icon(mut self, icon: impl Into<Icon>) -> Self {
        self.row = self.row.icon(icon);
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.row = self.row.checked(checked);
        self
    }

    pub fn only_if(mut self, possible: bool) -> Self {
        let disabled = self.row.is_disabled() || !possible;
        self.row = self.row.disabled(disabled);
        self
    }

    fn open_submenu(&self) -> Option<&Groups> {
        match &self.run {
            Run::Submenu(groups) if !self.row.is_disabled() => Some(groups),
            _ => None,
        }
    }
}

struct OpenLevels {
    menu: ContextMenu,
    close: Close,
    highlighted: Vec<Option<usize>>,
    focus: FocusHandle,
    focus_before: FocusHandle,
    is_closed: bool,
    _subscriptions: [Subscription; 2],
}

impl OpenLevels {
    fn new(menu: ContextMenu, close: Close, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let this = cx.weak_entity();
        let focus = cx.focus_handle();
        let focus_before = window.focused(cx).unwrap_or_else(|| focus.clone());
        window.focus(&focus, cx);
        let first = enabled_rows(&menu.groups).next();
        Self {
            highlighted: vec![first.filter(|_| menu.picks_first)],
            menu,
            close,
            focus,
            focus_before,
            is_closed: false,
            _subscriptions: [
                cx.intercept_keystrokes(move |event, window, cx| {
                    if let Some(this) = this.upgrade() {
                        Self::press(&this, &event.keystroke, window, cx);
                    }
                }),
                cx.on_release(|open, cx| PopoverDismissRegistry::unregister(&open.menu.id, cx)),
            ],
        }
    }

    fn close(this: &Entity<Self>, window: &mut Window, cx: &mut App) {
        this.read(cx).close.clone()(cx);
        Self::give_focus_back(this, window, cx);
    }

    fn give_focus_back(this: &Entity<Self>, window: &mut Window, cx: &mut App) {
        let (focus, before) = this.update(cx, |open, _| {
            open.is_closed = true;
            (open.focus.clone(), open.focus_before.clone())
        });
        if focus.is_focused(window) {
            window.focus(&before, cx);
        }
    }

    fn levels(&self) -> Vec<Groups> {
        let mut levels = vec![self.menu.groups.clone()];
        for index in &self.highlighted[..self.highlighted.len() - 1] {
            let opened = index.and_then(|index| row(&levels[levels.len() - 1], index));
            match opened.and_then(ContextMenuItem::open_submenu).cloned() {
                Some(submenu) => levels.push(submenu),
                None => break,
            }
        }
        levels
    }

    fn point_at(&mut self, depth: usize, index: usize, hovered: bool, cx: &mut Context<Self>) {
        let levels = self.levels();
        let Some(item) = levels.get(depth).and_then(|groups| row(groups, index)) else {
            return;
        };
        let is_highlighted = self.highlighted[depth] == Some(index);
        let opens = item.open_submenu().is_some();
        if hovered && !is_highlighted {
            self.highlighted.truncate(depth);
            self.highlighted.push(Some(index));
            self.highlighted.extend(opens.then_some(None));
        } else if !hovered && is_highlighted && !opens {
            self.highlighted[depth] = None;
        }
        cx.notify();
    }

    fn pick(this: &Entity<Self>, depth: usize, index: usize, window: &mut Window, cx: &mut App) {
        let levels = this.read(cx).levels();
        let item = levels.get(depth).and_then(|groups| row(groups, index));
        let enabled = item.filter(|item| !item.row.is_disabled());
        match enabled.map(|item| &item.run) {
            Some(Run::Command(run)) => {
                Self::close(this, window, cx);
                run(window, cx);
            }
            Some(Run::Submenu(groups)) => this.update(cx, |this, cx| {
                this.highlighted.truncate(depth);
                let first = enabled_rows(groups).next();
                this.highlighted.extend([Some(index), first]);
                cx.notify();
            }),
            None => {}
        }
    }

    fn press(this: &Entity<Self>, pressed: &Keystroke, window: &mut Window, cx: &mut App) {
        let key = pressed.key.as_str();
        let is_function_key = key.len() > 1 && key.starts_with('f');
        let held = pressed.modifiers;
        if held.control || held.alt || held.platform || is_function_key {
            return;
        }
        cx.stop_propagation();
        let open = this.read(cx);
        let levels = open.levels();
        let depth = levels.len() - 1;
        let at = open.highlighted[depth];
        let beside = open.menu.beside.clone();
        let submenu = at.and_then(|at| row(&levels[depth], at)?.open_submenu());
        let rows: Vec<usize> = enabled_rows(&levels[depth]).collect();
        let next = match (key, at) {
            ("down", Some(at)) => rows.iter().find(|row| **row > at).or(rows.first()),
            ("down" | "home", _) => rows.first(),
            ("up", Some(at)) => rows.iter().rfind(|row| **row < at).or(rows.last()),
            ("up" | "end", _) => rows.last(),
            ("enter" | "space", Some(at)) => return Self::pick(this, depth, at, window, cx),
            ("right", Some(at)) if submenu.is_some() => {
                return Self::pick(this, depth, at, window, cx);
            }
            ("left", _) if depth > 0 => {
                return this.update(cx, |this, cx| {
                    this.highlighted.truncate(depth);
                    cx.notify();
                });
            }
            ("left" | "right", _) => {
                return beside
                    .into_iter()
                    .for_each(|it| it(key == "right", window, cx));
            }
            ("escape" | "tab", _) => return Self::close(this, window, cx),
            _ => return,
        };
        this.update(cx, |this, cx| {
            this.highlighted.truncate(depth);
            this.highlighted.push(next.copied());
            cx.notify();
        });
    }
}

#[derive(Clone)]
pub struct ContextMenu {
    id: SharedString,
    at: PopoverAnchor,
    groups: Groups,
    width: Option<f32>,
    picks_first: bool,
    fades_in: bool,
    beside: Option<Beside>,
}

impl ContextMenu {
    pub fn new(
        id: impl Into<SharedString>,
        at: PopoverAnchor,
        groups: Vec<Vec<ContextMenuItem>>,
    ) -> Self {
        Self {
            id: id.into(),
            at,
            groups: groups.into(),
            width: None,
            picks_first: false,
            fades_in: false,
            beside: None,
        }
    }

    pub const fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub const fn picks_first(mut self, picks_first: bool) -> Self {
        self.picks_first = picks_first;
        self
    }

    pub const fn fades_in(mut self) -> Self {
        self.fades_in = true;
        self
    }

    pub fn beside(mut self, open_beside: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.beside = Some(Rc::new(open_beside));
        self
    }

    pub fn render(
        self,
        palette: SagePalette,
        window: &mut Window,
        on_close: impl Fn(&mut App) -> bool + 'static,
        cx: &mut App,
    ) -> AnyElement {
        let (id, at) = (self.id.clone(), self.at);
        let close: Close = Rc::new(on_close);
        let open = window.use_keyed_state(id.clone(), cx, |window, cx| {
            OpenLevels::new(self.clone(), close.clone(), window, cx)
        });
        let (levels, highlighted) = open.update(cx, |open, cx| {
            if open.is_closed {
                *open = OpenLevels::new(self.clone(), close.clone(), window, cx);
            }
            open.menu = self;
            open.close = close.clone();
            (open.levels(), open.highlighted.clone())
        });
        let (fixed, fades_in) = (open.read(cx).menu.width, open.read(cx).menu.fades_in);
        let mut widths: Vec<f32> = levels.iter().map(fitting_width).collect();
        widths[0] = fixed.map_or(widths[0], menu_width);
        let all: f32 = widths.iter().sum();
        let submenus = (levels.len() - 1) as f32;
        let too_wide = all + WINDOW_MARGIN - f32::from(window.viewport_size().width);
        let overlap = SUBMENU_OVERLAP.max(too_wide / submenus.max(1.0));
        let mut top = 0.0;
        let focused_level = highlighted.iter().rposition(Option::is_some);
        let cards = levels.iter().zip(highlighted).enumerate();
        let cards: Vec<_> = cards
            .map(|(depth, (groups, at))| {
                let card = render_level(&open, depth, groups, at, &palette, focused_level)
                    .w(px(widths[depth]))
                    .mt(px(top))
                    .when(depth > 0, |card| card.ml(px(-overlap)));
                top += height_above(groups, at.unwrap_or(0));
                card
            })
            .collect();
        let closing = open.clone();
        let content = h_flex()
            .id("context-menu-levels")
            .role(Role::Menu)
            .track_focus(&open.read(cx).focus)
            .items_start()
            .on_key_down(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                OpenLevels::close(&closing, window, cx);
            })
            .children(cards);
        let content = if fades_in {
            let fade = Animation::new(Duration::from_millis(100));
            content
                .with_animation("fade-in", fade, |menu, at| menu.opacity(0.2 + 0.8 * at))
                .into_any_element()
        } else {
            content.into_any_element()
        };
        let (open, handle) = (open.downgrade(), window.window_handle());
        render_popover_at(
            id,
            at,
            (overlap.mul_add(-submenus, all), 2.0),
            content,
            move |cx| {
                close(cx);
                if let Some(open) = open.upgrade() {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            OpenLevels::give_focus_back(&open, window, cx);
                        });
                    });
                }
                true
            },
            window,
            cx,
        )
    }
}

fn row(groups: &Groups, index: usize) -> Option<&ContextMenuItem> {
    groups.iter().flatten().nth(index)
}

fn render_level(
    open: &Entity<OpenLevels>,
    depth: usize,
    groups: &Groups,
    highlighted: Option<usize>,
    palette: &SagePalette,
    focused_level: Option<usize>,
) -> Stateful<Div> {
    let mut index = 0;
    let mut card = context_menu_surface(palette)
        .id(("context-menu-level", depth))
        .role(Role::Menu);
    for group in groups.iter().filter(|group| !group.is_empty()) {
        if index > 0 {
            card = card.child(context_menu_separator(palette));
        }
        for item in group {
            let (row, enabled) = (index, !item.row.is_disabled());
            let (pointed, picked) = (open.clone(), open.clone());
            card = card.child(
                item.row
                    .clone()
                    .build_compact(palette)
                    .when(enabled && highlighted == Some(row), |row| {
                        row.bg(palette.row_pressed)
                            .when(focused_level == Some(depth), |row| {
                                row.aria_active_descendant()
                            })
                    })
                    .on_hover(move |hovered, _, cx| {
                        pointed.update(cx, |open, cx| open.point_at(depth, row, *hovered, cx));
                    })
                    .on_click(first_click(move |_, window, cx| {
                        cx.stop_propagation();
                        OpenLevels::pick(&picked, depth, row, window, cx);
                    })),
            );
            index += 1;
        }
    }
    card
}

fn enabled_rows(groups: &Groups) -> impl Iterator<Item = usize> {
    let rows = groups.iter().flatten().enumerate();
    rows.filter_map(|(index, item)| (!item.row.is_disabled()).then_some(index))
}

fn height_above(groups: &Groups, index: usize) -> f32 {
    let mut rows = 0;
    let shown = groups.iter().filter(|group| !group.is_empty());
    let ends = shown.map(|group| {
        rows += group.len();
        rows
    });
    let separators = ends.take_while(|end| *end <= index).count();
    index as f32 * ROW_HEIGHT + separators as f32 * SEPARATOR_HEIGHT
}

fn fitting_width(groups: &Groups) -> f32 {
    let texts = groups.iter().flatten().map(|item| item.row.text_length());
    let longest = texts.max().unwrap_or(0).min(48);
    menu_width(MIN_WIDTH.max(longest as f32 * CHARACTER_WIDTH + ROOM_AROUND_TEXT))
}
