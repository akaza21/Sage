use gpui::{
    BoxShadow, Div, InteractiveElement as _, MouseButton, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, StyleRefinement, Styled as _, px,
};

use crate::theme::SagePalette;

pub fn accent_ring(palette: &SagePalette) -> Vec<BoxShadow> {
    let ring = BoxShadow::new(px(0.0), px(0.0), palette.accent);
    vec![ring.spread_radius(px(1.0)).inset()]
}

pub fn keyboard_ring(style: StyleRefinement, palette: &SagePalette) -> StyleRefinement {
    let ring = accent_ring(palette);
    style.border_color(palette.accent).shadow(ring)
}

pub trait KeyboardStop: Sized {
    fn keyboard_stop(self, palette: &SagePalette) -> Self;

    fn button_stop(self, label: impl Into<SharedString>, palette: &SagePalette) -> Self;

    fn menu_stop(self, label: impl Into<SharedString>, palette: &SagePalette) -> Self;
}

impl KeyboardStop for Stateful<Div> {
    fn keyboard_stop(self, palette: &SagePalette) -> Self {
        let palette = *palette;
        self.tab_index(0)
            .focus_visible(move |style| keyboard_ring(style, &palette))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
    }

    fn button_stop(self, label: impl Into<SharedString>, palette: &SagePalette) -> Self {
        self.role(Role::Button)
            .aria_label(label)
            .keyboard_stop(palette)
    }

    fn menu_stop(self, label: impl Into<SharedString>, palette: &SagePalette) -> Self {
        self.role(Role::MenuItem)
            .aria_label(label)
            .keyboard_stop(palette)
    }
}
