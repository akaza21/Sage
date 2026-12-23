use gpui::{AnyElement, Context, IntoElement as _, ParentElement as _, Styled as _, px};
use gpui_component::v_flex;
use sage_workbench_store::SurfacePreferences;

use super::SettingsView;
use super::ui::{card_section, divider, linear_card, section_header, setting_row, switch_control};
use crate::theme::SagePalette;

pub(super) fn render_surface(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let prefs = view.state.read(cx).surface_prefs;
    let switch = |id, on, next: SurfacePreferences| {
        switch_control(
            id,
            on,
            palette,
            cx.listener(move |this, _, _, cx| {
                this.state.update(cx, |s, cx| s.set_surface_prefs(next, cx));
            }),
        )
    };
    let sidebar = linear_card(palette)
        .child(setting_row(
            "Show labels",
            "Names beside the navigation icons.",
            palette,
            switch(
                "surface-show-labels",
                prefs.show_labels,
                SurfacePreferences {
                    show_labels: !prefs.show_labels,
                    ..prefs
                },
            ),
        ))
        .child(divider(palette))
        .child(setting_row(
            "Usage rings",
            "Codex, Claude and Antigravity limits at the bottom of the sidebar.",
            palette,
            switch(
                "surface-usage-rings",
                prefs.usage_rings,
                SurfacePreferences {
                    usage_rings: !prefs.usage_rings,
                    ..prefs
                },
            ),
        ));
    v_flex()
        .gap(px(24.0))
        .child(section_header(
            "Surface",
            "How the sidebar behaves.",
            palette,
        ))
        .child(card_section("Sidebar", None, sidebar, palette))
        .into_any_element()
}
