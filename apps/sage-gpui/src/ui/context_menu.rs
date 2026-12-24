use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, KeystrokeEvent, SharedString, Subscription, Window, div, prelude::*,
    px,
};

use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, PopoverPlacement, clamp_popover_rect,
    render_anchored_popover,
};
use crate::theme::SagePalette;

use super::{MenuRow, context_menu_separator, context_menu_surface, first_click};

const ROW_HEIGHT: f32 = 24.0;
const SEPARATOR_HEIGHT: f32 = 11.0;
const EDGE_HEIGHT: f32 = 10.0;

type Command = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct ContextMenuItem {
    id: SharedString,
    label: SharedString,
    keys: SharedString,
    enabled: bool,
    run: Command,
}

impl ContextMenuItem {
    pub fn new(
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            keys: SharedString::default(),
            enabled: true,
            run: Rc::new(run),
        }
    }

    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = keys.into();
        self
    }

    pub fn only_if(mut self, possible: bool) -> Self {
        self.enabled = possible;
        self
    }
}

struct MenuKeys {
    commands: Vec<Command>,
    highlighted: Option<usize>,
    _pressed: Subscription,
}

impl MenuKeys {
    fn new(cx: &mut Context<Self>) -> Self {
        let menu = cx.weak_entity();
        Self {
            commands: Vec::new(),
            highlighted: None,
            _pressed: cx.intercept_keystrokes(move |event, window, cx| {
                let pressed = menu.update(cx, |menu, cx| menu.press(event, cx));
                if let Ok(Some(command)) = pressed {
                    cx.stop_propagation();
                    command(window, cx);
                }
            }),
        }
    }

    fn press(&mut self, event: &KeystrokeEvent, cx: &mut Context<Self>) -> Option<Command> {
        let last = self.commands.len().checked_sub(1)?;
        self.highlighted = Some(match (event.keystroke.key.as_str(), self.highlighted) {
            ("enter", Some(index)) => return self.commands.get(index).cloned(),
            ("down", Some(index)) if index < last => index + 1,
            ("down" | "home", _) => 0,
            ("up", Some(index)) if index > 0 => index - 1,
            ("up" | "end", _) => last,
            _ => return None,
        });
        cx.notify();
        Some(Rc::new(|_, _| {}))
    }
}

pub struct ContextMenu<'a> {
    pub id: &'static str,
    pub width: f32,
    pub groups: Vec<Vec<ContextMenuItem>>,
    pub at: PopoverAnchor,
    pub host_bounds: &'a BoundsCell,
}

impl ContextMenu<'_> {
    pub fn render(
        self,
        palette: SagePalette,
        window: &mut Window,
        on_close: impl Fn(&mut App) + Clone + 'static,
        cx: &mut App,
    ) -> AnyElement {
        let menu_id = self.id;
        let groups: Vec<_> = self.groups.into_iter().filter(|g| !g.is_empty()).collect();
        let rows: usize = groups.iter().map(Vec::len).sum();
        let separators = groups.len().saturating_sub(1);
        let viewport = window.viewport_size();
        let host = self.host_bounds.get().unwrap_or_default();
        let height = rows as f32 * ROW_HEIGHT + separators as f32 * SEPARATOR_HEIGHT + EDGE_HEIGHT;
        let position = clamp_popover_rect(PopoverPlacement {
            anchor: self.at,
            width: self.width,
            height,
            viewport_w: f32::from(viewport.width),
            viewport_h: f32::from(viewport.height),
            container_origin: (f32::from(host.origin.x), f32::from(host.origin.y)),
            min_left: 8.0 - f32::from(host.origin.x),
            prefer_below: true,
            center_horizontally: false,
            gap_above: 2.0,
            gap_below: 2.0,
        });
        let top_edge = 8.0 - f32::from(host.origin.y);
        let lowest_top = f32::from(viewport.height) - height - 8.0 - f32::from(host.origin.y);
        let top = position.top.min(lowest_top).max(top_edge);
        let keys = window.use_keyed_state(menu_id, cx, |_, cx| MenuKeys::new(cx));
        let highlighted = keys.read(cx).highlighted;
        let mut commands: Vec<Command> = Vec::new();
        let mut card = context_menu_surface(&palette).w(px(self.width));
        for (index, group) in groups.into_iter().enumerate() {
            card = card
                .when(index > 0, |card| {
                    card.child(context_menu_separator(&palette))
                })
                .children(group.into_iter().map(|item| {
                    let is_highlighted = item.enabled && highlighted == Some(commands.len());
                    let close = on_close.clone();
                    let command: Command = Rc::new(move |window, cx| {
                        PopoverDismissRegistry::unregister(menu_id, cx);
                        close(cx);
                        (item.run)(window, cx);
                    });
                    if item.enabled {
                        commands.push(command.clone());
                    }
                    MenuRow::new(item.id.clone(), item.label.clone())
                        .disabled(!item.enabled)
                        .when(!item.keys.is_empty(), |row| row.shortcut(item.keys))
                        .build_compact(&palette)
                        .when(is_highlighted, |row| row.bg(palette.row_pressed))
                        .when(item.enabled, |row| {
                            row.on_click(first_click(move |_, window, cx| {
                                cx.stop_propagation();
                                command(window, cx);
                            }))
                        })
                }));
        }
        keys.update(cx, |keys, _| keys.commands = commands);
        render_anchored_popover(
            menu_id,
            div().absolute().left(px(position.left)).top(px(top)),
            card.into_any_element(),
            move |cx| {
                on_close(cx);
                true
            },
            cx,
        )
    }
}
