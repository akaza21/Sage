use std::rc::Rc;

use gpui::{AnyElement, App, Pixels, Point, Window, div, prelude::*, px};

use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverDismissRegistry, PopoverPlacement, clamp_popover_rect,
    render_anchored_popover,
};
use crate::theme::SagePalette;

use super::{MenuRow, context_menu_separator, context_menu_surface};

const ROW_HEIGHT: f32 = 24.0;
const SEPARATOR_HEIGHT: f32 = 11.0;
const EDGE_HEIGHT: f32 = 10.0;

type Command = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct ContextMenuItem {
    id: &'static str,
    label: &'static str,
    keys: &'static str,
    enabled: bool,
    run: Command,
}

impl ContextMenuItem {
    pub fn new(
        id: &'static str,
        label: &'static str,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id,
            label,
            keys: "",
            enabled: true,
            run: Rc::new(run),
        }
    }

    pub const fn keys(mut self, keys: &'static str) -> Self {
        self.keys = keys;
        self
    }

    pub const fn only_if(mut self, possible: bool) -> Self {
        self.enabled = possible;
        self
    }
}

pub struct ContextMenu<'a> {
    pub id: &'static str,
    pub width: f32,
    pub groups: Vec<Vec<ContextMenuItem>>,
    pub at: Point<Pixels>,
    pub host_bounds: &'a BoundsCell,
}

impl ContextMenu<'_> {
    pub fn render(
        self,
        palette: SagePalette,
        window: &Window,
        on_close: impl Fn(&mut App) + Clone + 'static,
        cx: &mut App,
    ) -> AnyElement {
        let menu_id = self.id;
        let groups: Vec<_> = self.groups.into_iter().filter(|g| !g.is_empty()).collect();
        let rows: usize = groups.iter().map(Vec::len).sum();
        let separators = groups.len().saturating_sub(1);
        let viewport = window.viewport_size();
        let host = self.host_bounds.get().unwrap_or_default();
        let position = clamp_popover_rect(PopoverPlacement {
            anchor: PopoverAnchor::Cursor(f32::from(self.at.x), f32::from(self.at.y)),
            width: self.width,
            height: rows as f32 * ROW_HEIGHT + separators as f32 * SEPARATOR_HEIGHT + EDGE_HEIGHT,
            viewport_w: f32::from(viewport.width),
            viewport_h: f32::from(viewport.height),
            container_origin: (f32::from(host.origin.x), f32::from(host.origin.y)),
            min_left: 8.0,
            prefer_below: true,
            center_horizontally: false,
            gap_above: 2.0,
            gap_below: 2.0,
        });
        let mut card = context_menu_surface(&palette).w(px(self.width));
        for (index, group) in groups.into_iter().enumerate() {
            card = card
                .when(index > 0, |card| {
                    card.child(context_menu_separator(&palette))
                })
                .children(group.into_iter().map(|item| {
                    let close = on_close.clone();
                    let row = MenuRow::new(item.id, item.label)
                        .disabled(!item.enabled)
                        .when(!item.keys.is_empty(), |row| row.shortcut(item.keys))
                        .build_compact(&palette);
                    row.when(item.enabled, |row| {
                        row.on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            PopoverDismissRegistry::unregister(menu_id, cx);
                            close(cx);
                            (item.run)(window, cx);
                        })
                    })
                }));
        }
        render_anchored_popover(
            menu_id,
            div()
                .absolute()
                .left(px(position.left))
                .top(px(position.top)),
            card.into_any_element(),
            move |cx| {
                on_close(cx);
                true
            },
            cx,
        )
    }
}
