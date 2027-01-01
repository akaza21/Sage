use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, BoxShadow, Div, ElementId, Global, InteractiveElement, Keystroke, MouseButton,
    ParentElement, Pixels, Point, Role, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, Toggled, Window, px, transparent_black,
};

use crate::popover::bounds_tracker;
use crate::theme::SagePalette;

const ROOM_AROUND: Pixels = px(12.0);

#[derive(Default)]
struct ReachedPlace(Option<Bounds<Pixels>>);

impl Global for ReachedPlace {}

pub fn follow_keyboard(
    area: Div,
    id: impl Into<ElementId>,
    scroll: &ScrollHandle,
) -> Stateful<Div> {
    let [reached, typed] = [(); 2].map(|()| scroll.clone());
    let area = area
        .on_children_prepainted(move |_, window, _| {
            if let Some(place) = window.take_autoscroll()
                && let Some(offset) = offset_to_show(&typed, place)
            {
                typed.set_offset(offset);
                window.on_next_frame(|window, _| window.refresh());
            }
        })
        .id(id)
        .overflow_y_scroll()
        .track_scroll(scroll);
    on_reached(area, scroll, move |offset, window, _| {
        reached.set_offset(offset);
        window.refresh();
    })
}

pub fn on_reached(
    area: Stateful<Div>,
    scroll: &ScrollHandle,
    show: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let scroll = scroll.clone();
    let held = Rc::new(move |window: &mut Window, cx: &mut App| {
        let place = cx.default_global::<ReachedPlace>().0.take();
        if let Some(offset) = place.and_then(|place| offset_to_show(&scroll, place)) {
            show(offset, window, cx);
        }
    });
    let released = held.clone();
    area.capture_key_down(|_, _, cx| cx.set_global(ReachedPlace(None)))
        .capture_key_up(|_, _, cx| cx.set_global(ReachedPlace(None)))
        .on_key_down(move |_, window, cx| held(window, cx))
        .on_key_up(move |_, window, cx| released(window, cx))
}

fn note_reached(place: &Cell<Bounds<Pixels>>, pressed: &Keystroke, cx: &mut App) {
    if !matches!(&*pressed.key, "pageup" | "pagedown" | "home" | "end") {
        cx.set_global(ReachedPlace(Some(place.get())));
    }
}

fn offset_to_show(scroll: &ScrollHandle, place: Bounds<Pixels>) -> Option<Point<Pixels>> {
    let (view, place) = (scroll.bounds(), place.dilate(ROOM_AROUND));
    let above = (view.top() - place.top()).max(px(0.0));
    let below = (place.bottom() - view.bottom()).max(px(0.0));
    if above == below || !(view.left()..view.right()).contains(&place.center().x) {
        return None;
    }
    let mut offset = scroll.offset();
    offset.y += if above > px(0.0) { above } else { -below };
    offset.y = offset.y.clamp(-scroll.max_offset().y, px(0.0));
    (offset != scroll.offset()).then_some(offset)
}

pub fn keyboard_ring(style: StyleRefinement, palette: &SagePalette) -> StyleRefinement {
    let ring = BoxShadow::new(px(0.0), px(0.0), palette.accent);
    let ring = ring.spread_radius(px(1.0)).inset();
    style.border_color(palette.accent).shadow(vec![ring])
}

pub trait Named: InteractiveElement {
    fn named(self, id: impl Into<SharedString>) -> Stateful<Self> {
        let id = id.into();
        let selector = id.clone();
        self.debug_selector(move || selector.to_string()).id(id)
    }
}

impl Named for Div {}

pub trait KeyboardStop: Sized {
    fn show_when_reached(self) -> Self;

    fn keyboard_stop(self, palette: &SagePalette) -> Self;

    fn keyboard_outline(self, palette: &SagePalette) -> Self;

    fn button_stop(self, label: impl Into<SharedString>, palette: &SagePalette) -> Self;

    fn choice_stop(
        self,
        label: impl Into<SharedString>,
        chosen: bool,
        palette: &SagePalette,
    ) -> Self;

    fn menu_stop(self, label: impl Into<SharedString>, palette: &SagePalette) -> Self;
}

impl<T: StatefulInteractiveElement + ParentElement + Styled> KeyboardStop for T {
    fn show_when_reached(self) -> Self {
        let place = Rc::new(Cell::new(Bounds::default()));
        let (held, released) = (place.clone(), place.clone());
        self.child(bounds_tracker(place))
            .on_key_down(move |event, _, cx| note_reached(&held, &event.keystroke, cx))
            .on_key_up(move |event, _, cx| note_reached(&released, &event.keystroke, cx))
    }

    fn keyboard_stop(self, palette: &SagePalette) -> Self {
        let palette = *palette;
        self.tab_index(0)
            .focus_visible(move |style| keyboard_ring(style, &palette))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .show_when_reached()
    }

    fn keyboard_outline(self, palette: &SagePalette) -> Self {
        let accent = palette.accent;
        self.border_1()
            .border_color(transparent_black())
            .focus_visible(move |style| style.border_color(accent))
    }

    fn button_stop(self, label: impl Into<SharedString>, palette: &SagePalette) -> Self {
        self.role(Role::Button)
            .aria_label(label)
            .keyboard_stop(palette)
    }

    fn choice_stop(
        self,
        label: impl Into<SharedString>,
        chosen: bool,
        palette: &SagePalette,
    ) -> Self {
        self.role(Role::RadioButton)
            .aria_label(label)
            .aria_toggled(Toggled::from(chosen))
            .keyboard_stop(palette)
    }

    fn menu_stop(self, label: impl Into<SharedString>, palette: &SagePalette) -> Self {
        self.role(Role::MenuItem)
            .aria_label(label)
            .keyboard_stop(palette)
    }
}
