use gpui::{
    Div, InteractiveElement as _, ParentElement as _, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
    transparent_black,
};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::theme::SagePalette;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layout {
    Wide,
    Mid,
    Narrow,
}

pub(super) struct Columns {
    pub(super) gap: f32,
    pub(super) subagents: Option<f32>,
    pub(super) update: Option<f32>,
    pub(super) status: f32,
    pub(super) updated: f32,
    pub(super) actions: f32,
}

impl Layout {
    pub(super) fn of_width(page_width: f32) -> Self {
        if page_width >= 1120.0 {
            Self::Wide
        } else if page_width >= 820.0 {
            Self::Mid
        } else {
            Self::Narrow
        }
    }

    pub(super) const fn inset(self) -> f32 {
        match self {
            Self::Wide => 55.0,
            Self::Mid => 28.0,
            Self::Narrow => 16.0,
        }
    }

    pub(super) const fn columns(self) -> Columns {
        match self {
            Self::Wide => Columns {
                gap: 15.0,
                subagents: Some(161.0),
                update: Some(345.0),
                status: 124.0,
                updated: 58.0,
                actions: 98.0,
            },
            Self::Mid => Columns {
                gap: 10.0,
                subagents: Some(144.0),
                update: Some(190.0),
                status: 104.0,
                updated: 56.0,
                actions: 92.0,
            },
            Self::Narrow => Columns {
                gap: 10.0,
                subagents: None,
                update: None,
                status: 104.0,
                updated: 56.0,
                actions: 92.0,
            },
        }
    }
}

pub(super) fn render_menu_button(
    id: &'static str,
    icon: AssetIcon,
    name: SharedString,
    layout: Layout,
    palette: SagePalette,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .relative()
        .tab_index(0)
        .h(px(30.0))
        .px(px(9.0))
        .gap(px(7.0))
        .flex_shrink_0()
        .items_center()
        .rounded(px(7.0))
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .text_size(px(12.5))
        .text_color(palette.text_secondary)
        .hover(move |style| style.bg(palette.row_hover))
        .focus_visible(move |style| style.border_color(palette.accent))
        .role(Role::Button)
        .child(Icon::new(icon).size(px(13.0)))
        .when(layout != Layout::Narrow, |button| {
            button.child(div().max_w(px(180.0)).truncate().child(name))
        })
        .child(Icon::new(IconName::ChevronDown).size(px(12.0)))
}
