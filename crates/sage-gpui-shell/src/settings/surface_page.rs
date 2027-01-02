//! Surface settings page: Sidebar, Now, Notifications, and Getting Started
//! (including `Replay Quick Tour` with a clean public callback hook for `walkthrough`).

use std::rc::Rc;

use gpui::{App, ClickEvent, Context, Div, Entity, Global, ParentElement as _, Window};
use gpui_component::IconName;
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::SurfacePreferences;

use super::SettingsView;
use super::rows::{choice_row, page, rows_section, switch_row};
use super::ui::{action_button, icon_setting_row};
use sage_gpui_core::state::{SurfacePage, WorkbenchState};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::toast;

type QuickTourHandler = Rc<dyn Fn(&mut Window, &mut App)>;

struct QuickTourReplayRegistry {
    handler: QuickTourHandler,
}
impl Global for QuickTourReplayRegistry {}

/// Registers the shell callback invoked by `Settings -> Surface -> Replay Quick Tour`.
/// During integration, wire this to `walkthrough`'s `StartQuickTour` action.
pub fn register_quick_tour_replay(cx: &mut App, handler: impl Fn(&mut Window, &mut App) + 'static) {
    cx.set_global(QuickTourReplayRegistry {
        handler: Rc::new(handler),
    });
}

/// Triggers the registered Quick Tour replay handler, or navigates cleanly to Surface -> Now
/// if no handler has been registered yet.
pub fn trigger_quick_tour_replay(
    state: &Entity<WorkbenchState>,
    window: &mut Window,
    cx: &mut App,
) {
    if let Some(handler) = cx
        .try_global::<QuickTourReplayRegistry>()
        .map(|reg| Rc::clone(&reg.handler))
    {
        handler(window, cx);
        return;
    }
    state.update(cx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
        s.open_surface_page(SurfacePage::Now, cx);
    });
    toast(state, "Returned to Surface.", false, cx);
}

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
    let getting_started = [
        icon_setting_row(
            AssetIcon::Sparkles,
            "Quick Tour",
            "Replay the 3-step introduction to Surface, New Thread, and Settings.",
            palette,
            action_button(
                "settings-replay-quick-tour",
                "Replay Quick Tour",
                AssetIcon::Sparkles,
                false,
                palette,
                cx.listener(|this, _, window, cx| {
                    trigger_quick_tour_replay(&this.state, window, cx);
                }),
            ),
        ),
        icon_setting_row(
            IconName::Bot,
            "Setup wizard",
            "Re-open the welcome setup for themes, local agents, and voice dictation.",
            palette,
            action_button(
                "open-setup-wizard",
                "Run setup wizard",
                IconName::Bot,
                false,
                palette,
                cx.listener(|this, _, _, cx| {
                    this.state.update(cx, |s, cx| s.open_onboarding(cx));
                }),
            ),
        ),
    ];

    page(
        "Surface",
        "What Now shows, how the sidebar behaves, and getting started.",
        palette,
    )
    .child(rows_section("Sidebar", None, sidebar, palette))
    .child(rows_section("Now", None, now, palette))
    .child(rows_section("Notifications", None, notifications, palette))
    .child(rows_section(
        "Getting started",
        None,
        getting_started,
        palette,
    ))
}
