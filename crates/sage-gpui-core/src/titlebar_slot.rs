//! Layout geometry and renderer slot decoupling the TitleBar from shell views (`Notch`, `EditorMenus`).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, IntoElement as _, ParentElement as _, Styled as _, Window,
    prelude::FluentBuilder as _,
};
use sage_domain::chat::WorkbenchWindowMode;

use crate::popover::BoundsCell;
use crate::state::WorkbenchState;

pub const ALL_TITLES_VIEWPORT: f32 = 1240.0;
pub const REST_HEIGHT: f32 = 28.0;

const COMPACT_VIEWPORT: f32 = 900.0;
const FULL_VIEWPORT: f32 = 1200.0;
const GAP_TO_BUTTONS: f32 = 10.0;
const GAP_TO_TITLE: f32 = 14.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Shape {
    pub center: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub struct NotchRoom {
    pub viewport: f32,
    pub buttons_left: f32,
}

impl NotchRoom {
    pub fn shows_only_icon(self) -> bool {
        self.viewport < COMPACT_VIEWPORT
    }

    pub fn shows_shortcut(self, waiting: usize) -> bool {
        self.viewport >= FULL_VIEWPORT || (!self.shows_only_icon() && waiting == 0)
    }

    pub fn rest(self, waiting: usize) -> Shape {
        let width = match self.viewport {
            w if w >= FULL_VIEWPORT => 280.0,
            w if w >= COMPACT_VIEWPORT => 200.0,
            _ => waiting
                .checked_ilog10()
                .map_or(32.0, |tens| 72.0 + 7.0 * tens as f32),
        };
        let clear_of_buttons = self.buttons_left - GAP_TO_BUTTONS - width / 2.0;
        Shape {
            center: clear_of_buttons.min(self.viewport / 2.0),
            width,
            height: REST_HEIGHT,
        }
    }

    pub fn grown(self, widest: f32, height: f32) -> Shape {
        let beside_buttons = widest.min(self.viewport - 240.0);
        if beside_buttons < 360.0 {
            let width = self.viewport - 132.0;
            return Shape {
                center: 8.0 + width / 2.0,
                width,
                height,
            };
        }
        Shape {
            center: self.viewport / 2.0,
            width: beside_buttons,
            height,
        }
    }

    pub fn title_right(self, waiting: usize) -> f32 {
        let rest = self.rest(waiting);
        rest.center - rest.width / 2.0 - GAP_TO_TITLE
    }
}

pub fn notch_room(buttons: &BoundsCell, window: &Window) -> NotchRoom {
    let viewport = f32::from(window.viewport_size().width);
    NotchRoom {
        viewport,
        buttons_left: buttons
            .get()
            .map_or(viewport, |bounds| f32::from(bounds.left())),
    }
}

pub type TitlebarButtonsChanged = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct TitlebarSlots {
    pub state: Entity<WorkbenchState>,
    pub editor_menus: AnyElement,
    pub buttons: BoundsCell,
    pub room: NotchRoom,
    pub notch_count: usize,
    pub on_buttons_changed: TitlebarButtonsChanged,
}

pub type TitlebarRenderer = Rc<dyn Fn(TitlebarSlots, &Window, &App) -> AnyElement>;

pub fn noop_titlebar_renderer() -> TitlebarRenderer {
    Rc::new(|slots, _, cx| {
        let is_editor = slots.state.read(cx).window_mode == WorkbenchWindowMode::Editor;
        gpui::div()
            .h(gpui::px(40.0))
            .w_full()
            .when(is_editor, |bar| bar.child(slots.editor_menus))
            .into_any_element()
    })
}
