use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, px,
};
use gpui_component::v_flex;
use sage_workbench_store::SurfacePreferences;

use super::SettingsView;
use super::ui::{
    SegmentSize, card_section, divider, linear_card, section_header, segment_pill, segmented_bar,
    setting_row, switch_control,
};
use crate::theme::SagePalette;

pub(super) fn render_surface(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let prefs = view.state.read(cx).surface_prefs;
    let save = |change: fn(&mut SurfacePreferences)| {
        cx.listener(
            move |this: &mut SettingsView, _: &gpui::ClickEvent, _, cx| {
                this.state.update(cx, |s, cx| {
                    let mut next = s.surface_prefs;
                    change(&mut next);
                    s.set_surface_prefs(next, cx);
                });
            },
        )
    };
    let switch = |title, about, id, on, toggle| {
        setting_row(
            title,
            about,
            palette,
            switch_control(id, on, palette, save(toggle)),
        )
    };
    let segment = |id: &'static str, label: &'static str, active, choose| {
        segment_pill(
            id,
            label,
            None,
            active,
            SegmentSize::Regular,
            palette,
            save(choose),
        )
        .debug_selector(move || id.to_owned())
    };
    let sidebar = linear_card(palette)
        .child(switch(
            "Show labels",
            "Names beside the navigation icons.",
            "surface-show-labels",
            prefs.show_labels,
            |p| p.show_labels = !p.show_labels,
        ))
        .child(divider(palette))
        .child(switch(
            "Usage rings",
            "Codex, Claude and Antigravity limits at the bottom of the sidebar.",
            "surface-usage-rings",
            prefs.usage_rings,
            |p| p.usage_rings = !p.usage_rings,
        ));
    let now = linear_card(palette)
        .child(switch(
            "Recent results",
            "Completed work, newest first.",
            "surface-recent-results",
            prefs.recent_results,
            |p| p.recent_results = !p.recent_results,
        ))
        .child(divider(palette))
        .child(switch(
            "Since you left",
            "A one-line summary when you return after a break.",
            "surface-since-you-left",
            prefs.since_you_left,
            |p| p.since_you_left = !p.since_you_left,
        ))
        .child(divider(palette))
        .child(setting_row(
            "After sending a new thread",
            "Stay on Now, or open the thread in Agent.",
            palette,
            segmented_bar(palette)
                .child(segment(
                    "surface-send-stays",
                    "Stay in Surface",
                    !prefs.open_new_threads_in_agent,
                    |p| p.open_new_threads_in_agent = false,
                ))
                .child(segment(
                    "surface-send-opens-agent",
                    "Open in Agent",
                    prefs.open_new_threads_in_agent,
                    |p| p.open_new_threads_in_agent = true,
                )),
        ));
    let notifications = linear_card(palette).child(switch(
        "When a thread needs you",
        "Show a notice in whichever level you are in.",
        "surface-request-notices",
        prefs.request_notices,
        |p| p.request_notices = !p.request_notices,
    ));
    v_flex()
        .gap(px(24.0))
        .child(section_header(
            "Surface",
            "What Now shows, and how the sidebar behaves.",
            palette,
        ))
        .child(card_section("Sidebar", None, sidebar, palette))
        .child(card_section("Now", None, now, palette))
        .child(card_section("Notifications", None, notifications, palette))
        .into_any_element()
}
