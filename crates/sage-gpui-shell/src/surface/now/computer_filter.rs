//! The button on Now that leaves only the threads of the computer in use.

use gpui::{
    App, Context, Div, InteractiveElement as _, Role, Stateful, StatefulInteractiveElement as _,
    Styled as _, Toggled, prelude::FluentBuilder as _,
};
use gpui_kit_assets::IconName as AssetIcon;

use super::NowPage;
use crate::surface::host_filter::HostFilter;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::quiet_button;

impl NowPage {
    pub(super) fn shown(&self, cx: &App) -> HostFilter {
        if self.only_this_computer {
            HostFilter::Host(self.state.read(cx).active_host_id())
        } else {
            HostFilter::All
        }
    }

    pub(super) fn render_only_this_computer(
        &self,
        palette: &SagePalette,
        cx: &Context<Self>,
    ) -> Option<Stateful<Div>> {
        let state = self.state.read(cx);
        if state.hosts.records.is_empty() {
            return None;
        }
        let is_on = self.only_this_computer;
        let label = if is_on {
            "Show all hosts".to_owned()
        } else {
            let name = state.host_display_name(&self.model.host_id);
            format!("Show only {name}")
        };
        let button = quiet_button("now-only-computer", AssetIcon::ListFilter, label, palette)
            .role(Role::Button)
            .aria_toggled(if is_on { Toggled::True } else { Toggled::False })
            .tab_index(0)
            .when(is_on, |button| {
                button
                    .text_color(palette.accent_text)
                    .bg(palette.row_selected)
            })
            .on_click(cx.listener(move |page, _, window, cx| {
                page.only_this_computer = !is_on;
                page.sig = None;
                page.sync(window, cx);
                cx.notify();
            }));
        Some(button)
    }
}
