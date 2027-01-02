use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui::{Div, Role};
use gpui_component::{Icon, IconName, h_flex, scroll::ScrollableElement as _, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_host_protocol::id::{HostId, HostInstanceId};

use super::menu_item::menu_item;
use super::page_menu::{PageMenu, menu_id};
use super::row_list::ListPage;
use super::thread_menu::MENU_W;
use sage_gpui_core::popover::{
    BoundsCell, anchor_from_button_bounds, bounds_tracker, popover_surface,
};
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{
    ComputerStatus, KeyboardStop as _, MenuRow, Named as _, host_icon_for, menu_width,
};

pub(super) const HOSTS: &str = "hosts";
const MAX_ROWS_H: f32 = 300.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::surface) enum HostFilter {
    #[default]
    All,
    Host(HostId),
}

impl HostFilter {
    pub(super) fn from_saved(saved: Option<&str>) -> Self {
        match saved {
            None | Some("") => Self::All,
            Some("local") => Self::Host(HostId::Local),
            Some(id) => match HostInstanceId::parse(id) {
                Ok(iid) => Self::Host(HostId::Remote(iid)),
                Err(_) => Self::All,
            },
        }
    }

    pub(super) fn to_saved(self) -> Option<String> {
        match self {
            Self::All => None,
            Self::Host(HostId::Local) => Some("local".to_owned()),
            Self::Host(HostId::Remote(iid)) => Some(iid.to_string()),
        }
    }

    pub(super) fn shows(&self, host_id: HostId) -> bool {
        match self {
            Self::All => true,
            Self::Host(target) => *target == host_id,
        }
    }

    pub(super) fn shows_row(&self, row: &sage_gpui_core::state::ThreadRow) -> bool {
        match self {
            Self::All => true,
            Self::Host(target) => row.has_host(*target),
        }
    }

    pub(super) fn is_offered(self, state: &WorkbenchState) -> bool {
        !state.hosts.records.is_empty() || self != Self::All
    }

    pub(super) fn name(self, state: &WorkbenchState) -> SharedString {
        match self {
            Self::All => "All hosts".into(),
            Self::Host(host_id) => state.host_display_name(&host_id).into(),
        }
    }
}

#[derive(Default)]
pub(super) struct HostChoice {
    pub(super) shown: HostFilter,
    button: BoundsCell,
}

/// A page whose rows come from several computers, and that can show one of them alone.
pub(super) trait HostFiltered: ListPage {
    const HOST_BUTTON: &str;

    fn host_choice(&self) -> &HostChoice;
    fn show_host(&mut self, shown: HostFilter, cx: &mut Context<Self>);

    fn render_host_button(&self, is_narrow: bool, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let choice = self.host_choice();
        let state = self.state().read(cx);
        if !choice.shown.is_offered(state) {
            return None;
        }
        let (palette, name) = (state.palette(), choice.shown.name(state));
        let icon = match choice.shown {
            HostFilter::All => AssetIcon::Network,
            HostFilter::Host(host_id) => host_icon_for(&host_id),
        };
        let label = format!("Host: {name}");
        let button = filter_button(Self::HOST_BUTTON, icon, name, is_narrow, palette)
            .when(choice.shown != HostFilter::All, |button| {
                button.text_color(palette.text_primary)
            })
            .aria_label(label)
            .on_click(cx.listener(|this, _, window, cx| {
                this.toggle_menu(HOSTS, None, window, cx);
            }))
            .child(bounds_tracker(choice.button.clone()));
        Some(button)
    }

    fn render_host_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.list().shows_menu(HOSTS) {
            return None;
        }
        let choice = self.host_choice();
        let state = self.state().read(cx);
        let palette = &state.palette();
        let each = state.all_known_hosts().into_iter().map(HostFilter::Host);
        let rows: Vec<_> = std::iter::once(HostFilter::All)
            .chain(each)
            .enumerate()
            .map(|(index, filter)| {
                let name = filter.name(state);
                let row = match filter {
                    HostFilter::All => MenuRow::new(format!("{}-all", Self::HOST_BUTTON), name),
                    HostFilter::Host(host_id) => {
                        let status = ComputerStatus::of_host(state, &host_id, palette);
                        let label = if status.is_connected {
                            name
                        } else {
                            format!("{name} ({} · cached)", status.words).into()
                        };
                        MenuRow::new(format!("{}-{host_id}", Self::HOST_BUTTON), label)
                            .icon(host_icon_for(&host_id))
                    }
                };
                let row = row.checked(choice.shown == filter);
                menu_item(row, index, palette, cx, move |this: &mut Self, cx| {
                    this.show_host(filter, cx);
                })
            })
            .collect();
        let width = menu_width(MENU_W);
        let content = popover_surface(palette).w(px(width)).child(
            v_flex()
                .id(format!("{}-rows", Self::HOST_BUTTON))
                .max_h(px(MAX_ROWS_H))
                .overflow_y_scrollbar()
                .children(rows),
        );
        let menu = PageMenu {
            id: menu_id(HOSTS),
            anchor: anchor_from_button_bounds(&choice.button, choice.button.get()?.center()),
            width,
            focus: &self.list().menu_focus,
            close: Self::close_menu,
        };
        Some(menu.render(content, window, cx).into_any_element())
    }
}

pub(super) fn bar_button(id: impl Into<SharedString>, palette: SagePalette) -> Stateful<Div> {
    h_flex()
        .named(id)
        .role(Role::Button)
        .tab_index(0)
        .h(px(30.0))
        .gap(px(7.0))
        .flex_shrink_0()
        .rounded(px(7.0))
        .keyboard_outline(&palette)
        .cursor_pointer()
        .text_size(ui_px(12.5))
        .text_color(palette.text_secondary)
}

pub(super) fn filter_button(
    id: &'static str,
    icon: AssetIcon,
    name: SharedString,
    is_narrow: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    bar_button(id, palette)
        .relative()
        .px(px(9.0))
        .hover(move |style| style.bg(palette.row_hover))
        .child(Icon::new(icon).size(px(13.0)))
        .when(!is_narrow, |button| {
            button.child(div().max_w(px(180.0)).truncate().child(name))
        })
        .child(Icon::new(IconName::ChevronDown).size(px(12.0)))
}
