use gpui::{ClickEvent, Context, Div, ParentElement as _};
use sage_workbench_store::SurfacePreferences;

use super::SettingsView;
use super::rows::{choice_row, page, rows_card, switch_row};
use super::ui::card_section;
use crate::theme::SagePalette;

pub(super) fn render_surface(
    view: &SettingsView,
    palette: SagePalette,
    cx: &mut Context<SettingsView>,
) -> Div {
    let prefs = view.state.read(cx).surface_prefs;
    let save = |this: &SettingsView,
                cx: &mut Context<SettingsView>,
                change: &dyn Fn(&mut SurfacePreferences)| {
        this.state.update(cx, |s, cx| {
            let mut next = s.surface_prefs;
            change(&mut next);
            s.set_surface_prefs(next, cx);
        });
    };
    let switch = |id, title, detail, on, toggle: fn(&mut SurfacePreferences)| {
        let on_click = cx.listener(move |this: &mut SettingsView, _: &ClickEvent, _, cx| {
            save(this, cx, &toggle);
        });
        switch_row(id, title, detail, on, palette, on_click)
    };
    let sidebar = [
        switch(
            "surface-show-labels",
            "Show labels",
            "Names beside the navigation icons.",
            prefs.show_labels,
            |p| p.show_labels = !p.show_labels,
        ),
        switch(
            "surface-usage-rings",
            "Usage rings",
            "Codex, Claude and Antigravity limits at the bottom of the sidebar.",
            prefs.usage_rings,
            |p| p.usage_rings = !p.usage_rings,
        ),
    ];
    let now = [
        switch(
            "surface-recent-results",
            "Recent results",
            "Completed work, newest first.",
            prefs.recent_results,
            |p| p.recent_results = !p.recent_results,
        ),
        switch(
            "surface-since-you-left",
            "Since you left",
            "A one-line summary when you return after a break.",
            prefs.since_you_left,
            |p| p.since_you_left = !p.since_you_left,
        ),
        choice_row(
            "After sending a new thread",
            "Stay on Now, or open the thread in Agent.",
            [
                ("surface-send-stays", "Stay in Surface", false),
                ("surface-send-opens-agent", "Open in Agent", true),
            ],
            &prefs.open_new_threads_in_agent,
            palette,
            cx,
            move |this, opens, _, cx| save(this, cx, &|p| p.open_new_threads_in_agent = opens),
        ),
    ];
    let notifications = [switch(
        "surface-request-notices",
        "When a thread needs you",
        "Show a notice in whichever level you are in.",
        prefs.request_notices,
        |p| p.request_notices = !p.request_notices,
    )];
    page(
        "Surface",
        "What Now shows, and how the sidebar behaves.",
        palette,
    )
    .child(card_section(
        "Sidebar",
        None,
        rows_card(sidebar, palette),
        palette,
    ))
    .child(card_section("Now", None, rows_card(now, palette), palette))
    .child(card_section(
        "Notifications",
        None,
        rows_card(notifications, palette),
        palette,
    ))
}
